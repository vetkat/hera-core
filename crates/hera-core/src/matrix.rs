use crate::action::MatrixAction;
use crate::input::{Input, MatrixInput};
use crate::traits::MatrixTransport;
use anyhow::Context;
use async_trait::async_trait;
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::room::Room;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::reaction::{OriginalSyncReactionEvent, ReactionEventContent};
use matrix_sdk::ruma::events::relation::{Annotation, InReplyTo, Reply};
use matrix_sdk::ruma::events::room::encrypted::OriginalSyncRoomEncryptedEvent;
use matrix_sdk::ruma::events::room::message::{
    MessageFormat, MessageType, OriginalSyncRoomMessageEvent, Relation, RoomMessageEventContent,
};
use matrix_sdk::ruma::events::room::redaction::OriginalSyncRoomRedactionEvent;
use matrix_sdk::ruma::{
    EventId, MilliSecondsSinceUnixEpoch, OwnedDeviceId, OwnedEventId, OwnedRoomId, OwnedUserId,
    RoomId, UserId,
};
use matrix_sdk::{Client, LoopCtrl, RoomMemberships, RoomState, SessionMeta, SessionTokens};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::time::timeout;

/// The time limit of one call of [`MatrixTransport::send`] or [`MatrixTransport::members`].
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// The wait after a sync that failed.
const SYNC_RETRY: Duration = Duration::from_secs(5);

/// An event gives an input only when its time stamp differs at most this much from the clock.
const MAX_AGE: Duration = Duration::from_secs(120);

/// The age rule: tells if an event with the time stamp `event_ms` is current at `now_ms`.
///
/// Both values are milliseconds since 1970. The limit holds before and after `now_ms`.
fn is_current(now_ms: u64, event_ms: u64) -> bool {
    u128::from(now_ms.abs_diff(event_ms)) <= MAX_AGE.as_millis()
}

/// Tells if the bot must ignore an event, by its sender and its time stamp.
fn ignored(own: &str, now_ms: u64, sender: &UserId, sent: MilliSecondsSinceUnixEpoch) -> bool {
    sender.as_str() == own || !is_current(now_ms, sent.get().into())
}

/// Turns a message into an input, or into `None` when the bot must not react to it.
///
/// Only a message of type `m.text` gives an input. An edit gives none.
fn message_input(
    room: &str,
    own: &str,
    now_ms: u64,
    event: &OriginalSyncRoomMessageEvent,
) -> Option<MatrixInput> {
    if ignored(own, now_ms, &event.sender, event.origin_server_ts) {
        return None;
    }
    let MessageType::Text(text) = &event.content.msgtype else {
        return None;
    };
    let thread_root = match &event.content.relates_to {
        Some(Relation::Replacement(_)) => return None,
        Some(Relation::Thread(thread)) => Some(thread.event_id.to_string()),
        _ => None,
    };
    let formatted_html = text
        .formatted
        .as_ref()
        .filter(|formatted| formatted.format == MessageFormat::Html)
        .map(|formatted| formatted.body.clone());
    Some(MatrixInput::Message {
        room: room.to_owned(),
        sender: event.sender.to_string(),
        body: text.body.clone(),
        event_id: event.event_id.to_string(),
        formatted_html,
        thread_root,
    })
}

/// Turns a reaction into an input, or into `None` when the bot must not react to it.
fn reaction_input(
    room: &str,
    own: &str,
    now_ms: u64,
    event: &OriginalSyncReactionEvent,
) -> Option<MatrixInput> {
    if ignored(own, now_ms, &event.sender, event.origin_server_ts) {
        return None;
    }
    Some(MatrixInput::Reaction {
        room: room.to_owned(),
        sender: event.sender.to_string(),
        target_event_id: event.content.relates_to.event_id.to_string(),
        emoji: event.content.relates_to.key.clone(),
    })
}

/// Turns a redaction into an input, or into `None` when the bot must not react to it.
///
/// Old room versions have the id of the redacted event at the top of the redaction, new ones in
/// its content. The top is read first.
fn redaction_input(
    room: &str,
    own: &str,
    now_ms: u64,
    event: &OriginalSyncRoomRedactionEvent,
) -> Option<MatrixInput> {
    if ignored(own, now_ms, &event.sender, event.origin_server_ts) {
        return None;
    }
    // The SDK does not read a redaction that has the id in neither place, so the `?` is for the
    // types only.
    let redacted = event.redacts.as_ref().or(event.content.redacts.as_ref())?;
    Some(MatrixInput::Redaction {
        room: room.to_owned(),
        sender: event.sender.to_string(),
        redacted_event_id: redacted.to_string(),
    })
}

/// Gives the input for a change of the link, from its old state and the result of one sync.
///
/// The router sends these inputs on to the plugins, so each comes once for each change.
fn link_input(was_up: bool, sync_ok: bool) -> Option<MatrixInput> {
    match (was_up, sync_ok) {
        (false, true) => Some(MatrixInput::Connected),
        (true, false) => Some(MatrixInput::Disconnected),
        (true, true) | (false, false) => None,
    }
}

/// What the client sends to a room for one action.
#[derive(Debug)]
enum Outgoing {
    /// A message event.
    Message(Box<RoomMessageEventContent>),
    /// A reaction event.
    Reaction(ReactionEventContent),
    /// A redaction of the event `target`.
    Redaction {
        /// The event to redact.
        target: OwnedEventId,
        /// The reason, if the action has one.
        reason: Option<String>,
    },
}

/// Checks the ids of `action` and builds the request for it. It sends nothing.
fn outgoing(action: &MatrixAction) -> anyhow::Result<(OwnedRoomId, Outgoing)> {
    let (room, request) = match action {
        MatrixAction::Message { room, body } => (
            room,
            Outgoing::Message(Box::new(RoomMessageEventContent::text_plain(body.as_str()))),
        ),
        MatrixAction::MessageFormatted { room, plain, html } => (
            room,
            Outgoing::Message(Box::new(RoomMessageEventContent::text_html(
                plain.as_str(),
                html.as_str(),
            ))),
        ),
        MatrixAction::Reply {
            room,
            in_reply_to,
            body,
        } => {
            let mut content = RoomMessageEventContent::text_plain(body.as_str());
            let target = InReplyTo::new(event_id(in_reply_to)?);
            content.relates_to = Some(Relation::Reply(Reply::new(target)));
            (room, Outgoing::Message(Box::new(content)))
        }
        MatrixAction::React {
            room,
            target,
            emoji,
        } => {
            let annotation = Annotation::new(event_id(target)?, emoji.clone());
            (
                room,
                Outgoing::Reaction(ReactionEventContent::new(annotation)),
            )
        }
        MatrixAction::Redact {
            room,
            target,
            reason,
        } => (
            room,
            Outgoing::Redaction {
                target: event_id(target)?,
                reason: reason.clone(),
            },
        ),
    };
    let room = OwnedRoomId::try_from(room.as_str())
        .with_context(|| format!("`{room}` is not a valid room id"))?;
    Ok((room, request))
}

/// Reads an event id from an action.
fn event_id(text: &str) -> anyhow::Result<OwnedEventId> {
    EventId::parse(text).with_context(|| format!("`{text}` is not a valid event id"))
}

/// What [`MatrixClient::connect`] needs. The runtime fills it from the configuration.
///
/// Its `Debug` text shows neither the access token, the store passphrase nor the recovery key.
pub struct MatrixConfig {
    /// The URL of the homeserver.
    pub homeserver_url: String,
    /// The full Matrix id of the bot, such as `@hera:example.org`.
    pub user_id: String,
    /// The device id that the operator chose at the manual login.
    pub device_id: String,
    /// The access token that the manual login gave.
    pub access_token: String,
    /// The directory of the SDK store.
    pub store_dir: PathBuf,
    /// The passphrase that encrypts the SDK store. The bot cannot change it: a new passphrase
    /// needs a new store and a new device.
    pub store_passphrase: String,
    /// The recovery key of the account, if the device must get the cross-signing keys.
    pub recovery_key: Option<String>,
}

impl fmt::Debug for MatrixConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MatrixConfig")
            .field("homeserver_url", &self.homeserver_url)
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .field("store_dir", &self.store_dir)
            .finish_non_exhaustive()
    }
}

/// The current time in milliseconds since 1970, for the age rule.
fn now_ms() -> u64 {
    let since_1970 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since_1970.as_millis()).unwrap_or(u64::MAX)
}

/// Tells if this device has the cross-signing keys of the account.
async fn has_cross_signing_keys(client: &Client) -> bool {
    client
        .encryption()
        .cross_signing_status()
        .await
        .is_some_and(|status| status.is_complete())
}

/// The [`MatrixTransport`] on `matrix-sdk`: one device of the account of the bot.
///
/// No test runs this type, because it talks to a homeserver. Its rules with branches are in the
/// pure functions of this module.
#[derive(Debug, Clone)]
pub struct MatrixClient {
    client: Client,
}

impl MatrixClient {
    /// Opens the SDK store, restores the session of the device and checks the access token.
    ///
    /// If the configuration has a recovery key and the device does not have the cross-signing
    /// keys, the client uses the key. The function returns an error of any step: the bot must
    /// not start then.
    pub async fn connect(config: &MatrixConfig) -> anyhow::Result<Self> {
        let client = Client::builder()
            .homeserver_url(&config.homeserver_url)
            .sqlite_store(&config.store_dir, Some(&config.store_passphrase))
            .request_config(RequestConfig::short_retry())
            .build()
            .await
            .context("cannot open the SDK store or reach the homeserver")?;

        let user_id = OwnedUserId::try_from(config.user_id.as_str())
            .with_context(|| format!("`{}` is not a valid user id", config.user_id))?;
        let device_id = OwnedDeviceId::from(config.device_id.as_str());
        let session = MatrixSession {
            meta: SessionMeta {
                user_id: user_id.clone(),
                device_id: device_id.clone(),
            },
            tokens: SessionTokens {
                access_token: config.access_token.clone(),
                refresh_token: None,
            },
        };
        client.restore_session(session).await.with_context(|| {
            format!("cannot restore the session of {user_id}, device {device_id}")
        })?;

        let owner = client
            .whoami()
            .await
            .context("the homeserver does not accept the access token")?;
        if owner.user_id != user_id || owner.device_id.as_ref() != Some(&device_id) {
            anyhow::bail!(
                "the access token is of {}, device {:?}, not of {user_id}, device {device_id}",
                owner.user_id,
                owner.device_id
            );
        }

        if let Some(key) = &config.recovery_key {
            client
                .encryption()
                .wait_for_e2ee_initialization_tasks()
                .await;
            if !has_cross_signing_keys(&client).await {
                if let Err(error) = client.encryption().recovery().recover(key).await {
                    // The key can give the cross-signing keys and then fail on the key backup.
                    if !has_cross_signing_keys(&client).await {
                        return Err(error).context("cannot use the recovery key");
                    }
                    tracing::warn!(%error, "the recovery key gave the keys, with an error");
                }
            }
        }
        Ok(Self { client })
    }

    /// Gives the runtime the inputs of Matrix, until the homeserver refuses the access token.
    ///
    /// Call it once. It sends [`MatrixInput::Connected`] first. It returns only with an error.
    /// To stop it, drop its future. A closed `inbound` channel is not an error: the inputs
    /// then go nowhere.
    pub async fn run_sync(&self, inbound: mpsc::Sender<Input>) -> anyhow::Result<()> {
        let own = self
            .client
            .user_id()
            .context("the SDK client has no session")?
            .to_string();

        // The send fails only when the runtime stopped.
        let _ = inbound.send(Input::Matrix(MatrixInput::Connected)).await;

        let (tx, me) = (inbound.clone(), own.clone());
        self.client
            .add_event_handler(move |event: OriginalSyncRoomMessageEvent, room: Room| {
                let (tx, me) = (tx.clone(), me.clone());
                async move {
                    let input = message_input(room.room_id().as_str(), &me, now_ms(), &event);
                    forward(&tx, input).await;
                }
            });
        let (tx, me) = (inbound.clone(), own.clone());
        self.client
            .add_event_handler(move |event: OriginalSyncReactionEvent, room: Room| {
                let (tx, me) = (tx.clone(), me.clone());
                async move {
                    let input = reaction_input(room.room_id().as_str(), &me, now_ms(), &event);
                    forward(&tx, input).await;
                }
            });
        let (tx, me) = (inbound.clone(), own);
        self.client
            .add_event_handler(move |event: OriginalSyncRoomRedactionEvent, room: Room| {
                let (tx, me) = (tx.clone(), me.clone());
                async move {
                    let input = redaction_input(room.room_id().as_str(), &me, now_ms(), &event);
                    forward(&tx, input).await;
                }
            });
        self.client.add_event_handler(
            |event: OriginalSyncRoomEncryptedEvent, room: Room| async move {
                // Without the age rule, a new SDK store gives one line for each old event.
                if is_current(now_ms(), event.origin_server_ts.get().into()) {
                    tracing::warn!(
                        room = %room.room_id(),
                        event = %event.event_id,
                        "cannot decrypt an event"
                    );
                }
            },
        );

        // `connect` reached the homeserver, so the link counts as up before the first sync.
        let was_up = AtomicBool::new(true);
        let rooms_logged = AtomicBool::new(false);
        let (was_up, rooms_logged, inbound) = (&was_up, &rooms_logged, &inbound);
        self.client
            .sync_with_result_callback(SyncSettings::default(), |result| async move {
                let sync_ok = result.is_ok();
                let change = link_input(was_up.swap(sync_ok, Ordering::Relaxed), sync_ok);
                forward(inbound, change).await;
                match result {
                    Ok(_) => {
                        if !rooms_logged.swap(true, Ordering::Relaxed) {
                            let rooms: Vec<String> = self
                                .client
                                .joined_rooms()
                                .iter()
                                .map(|room| room.room_id().to_string())
                                .collect();
                            tracing::info!(?rooms, "the first sync worked");
                        }
                    }
                    Err(error)
                        if matches!(
                            error.client_api_error_kind(),
                            Some(ErrorKind::UnknownToken { .. })
                        ) =>
                    {
                        return Err(error);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "a sync failed");
                        tokio::time::sleep(SYNC_RETRY).await;
                    }
                }
                Ok(LoopCtrl::Continue)
            })
            .await
            .context("the homeserver refuses the access token")
    }

    /// Looks up a room that the bot is a member of.
    fn joined_room(&self, room_id: &RoomId) -> anyhow::Result<Room> {
        let room = self
            .client
            .get_room(room_id)
            .with_context(|| format!("the bot does not know the room {room_id}"))?;
        // The SDK checks this for a message, but not for a redaction or for the members.
        if room.state() != RoomState::Joined {
            anyhow::bail!("the bot is not joined to the room {room_id}");
        }
        Ok(room)
    }
}

/// Sends an input to the runtime, if there is one.
async fn forward(inbound: &mpsc::Sender<Input>, input: Option<MatrixInput>) {
    if let Some(input) = input {
        // The send fails only when the runtime stopped. The input then goes nowhere.
        let _ = inbound.send(Input::Matrix(input)).await;
    }
}

#[async_trait]
impl MatrixTransport for MatrixClient {
    async fn send(&self, action: MatrixAction) -> anyhow::Result<()> {
        let (room_id, request) = outgoing(&action)?;
        let room = self.joined_room(&room_id)?;
        let sent = async {
            match request {
                Outgoing::Message(content) => {
                    room.send(*content).await?;
                }
                Outgoing::Reaction(content) => {
                    room.send(content).await?;
                }
                Outgoing::Redaction { target, reason } => {
                    room.redact(&target, reason.as_deref(), None).await?;
                }
            }
            anyhow::Ok(())
        };
        timeout(SEND_TIMEOUT, sent)
            .await
            .context("the homeserver did not answer in time; the result is not known")?
    }

    async fn members(&self, room: &str) -> anyhow::Result<Vec<String>> {
        let room_id = OwnedRoomId::try_from(room)
            .with_context(|| format!("`{room}` is not a valid room id"))?;
        let room = self.joined_room(&room_id)?;
        let members = timeout(SEND_TIMEOUT, room.members(RoomMemberships::JOIN))
            .await
            .context("the homeserver did not answer in time")??;
        Ok(members
            .iter()
            .map(|member| member.user_id().to_string())
            .collect())
    }
}

// Run with `cargo kani -p hera-core` (see docs/verification.md).
#[cfg(kani)]
mod proofs {
    use super::*;

    /// The age rule: an event is current exactly when its time stamp is at most `MAX_AGE`
    /// before or after the clock. For each pair of 64-bit values, with no overflow.
    #[kani::proof]
    fn the_age_rule_is_the_distance_to_the_clock_on_both_sides() {
        let (now_ms, event_ms): (u64, u64) = (kani::any(), kani::any());
        let limit: u64 = 120_000;
        assert!(MAX_AGE.as_millis() == 120_000);
        let current = if now_ms >= event_ms {
            now_ms - event_ms <= limit
        } else {
            event_ms - now_ms <= limit
        };
        assert!(is_current(now_ms, event_ms) == current);
        assert!(is_current(now_ms, event_ms) == is_current(event_ms, now_ms));
    }

    /// One step of the link: an input comes exactly when the result of the sync differs from
    /// the state of the link, and it names the new state. So over any number of syncs,
    /// `Connected` and `Disconnected` take turns. All 4 inputs.
    #[kani::proof]
    fn a_link_input_comes_exactly_for_a_change_and_names_the_new_state() {
        let (was_up, sync_ok): (bool, bool) = (kani::any(), kani::any());
        match link_input(was_up, sync_ok) {
            None => assert!(was_up == sync_ok),
            Some(MatrixInput::Connected) => assert!(!was_up && sync_ok),
            Some(MatrixInput::Disconnected) => assert!(was_up && !sync_ok),
            Some(_) => assert!(false),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const ROOM: &str = "!r:hs";
    const OWN: &str = "@hera:hs";
    const NOW: u64 = 1_000_000;
    const LIMIT: u64 = 120_000;

    /// An event of `kind` from `sender`, with the time stamp `NOW`.
    fn event(kind: &str, sender: &str, content: Value) -> Value {
        json!({
            "type": kind,
            "event_id": "$e1:hs",
            "sender": sender,
            "origin_server_ts": NOW,
            "content": content,
        })
    }

    fn message(sender: &str, content: Value) -> OriginalSyncRoomMessageEvent {
        serde_json::from_value(event("m.room.message", sender, content)).unwrap()
    }

    fn text(sender: &str) -> OriginalSyncRoomMessageEvent {
        message(sender, json!({"msgtype": "m.text", "body": "!ping"}))
    }

    fn reaction(sender: &str) -> OriginalSyncReactionEvent {
        let content = json!({"m.relates_to": {
            "rel_type": "m.annotation", "event_id": "$t1:hs", "key": "👍",
        }});
        serde_json::from_value(event("m.reaction", sender, content)).unwrap()
    }

    /// A redaction with the target at the top of the event, as old room versions have it.
    fn redaction_top(sender: &str) -> OriginalSyncRoomRedactionEvent {
        let mut value = event("m.room.redaction", sender, json!({}));
        value["redacts"] = json!("$t1:hs");
        serde_json::from_value(value).unwrap()
    }

    /// A redaction with the target in the content, as new room versions have it.
    fn redaction_content(sender: &str) -> OriginalSyncRoomRedactionEvent {
        let content = json!({"redacts": "$t1:hs"});
        serde_json::from_value(event("m.room.redaction", sender, content)).unwrap()
    }

    fn plain_message(body: &str) -> MatrixInput {
        MatrixInput::Message {
            room: ROOM.into(),
            sender: "@a:hs".into(),
            body: body.into(),
            event_id: "$e1:hs".into(),
            formatted_html: None,
            thread_root: None,
        }
    }

    fn the_reaction() -> MatrixInput {
        MatrixInput::Reaction {
            room: ROOM.into(),
            sender: "@a:hs".into(),
            target_event_id: "$t1:hs".into(),
            emoji: "👍".into(),
        }
    }

    fn the_redaction() -> MatrixInput {
        MatrixInput::Redaction {
            room: ROOM.into(),
            sender: "@a:hs".into(),
            redacted_event_id: "$t1:hs".into(),
        }
    }

    #[test]
    fn inbound_1_text_message_gives_a_message() {
        assert_eq!(
            message_input(ROOM, OWN, NOW, &text("@a:hs")),
            Some(plain_message("!ping"))
        );
    }

    #[test]
    fn inbound_2_html_body_and_thread_root_are_copied() {
        let event = message(
            "@a:hs",
            json!({
                "msgtype": "m.text", "body": "hi",
                "format": "org.matrix.custom.html", "formatted_body": "<b>hi</b>",
                "m.relates_to": {"rel_type": "m.thread", "event_id": "$root:hs"},
            }),
        );
        assert_eq!(
            message_input(ROOM, OWN, NOW, &event),
            Some(MatrixInput::Message {
                room: ROOM.into(),
                sender: "@a:hs".into(),
                body: "hi".into(),
                event_id: "$e1:hs".into(),
                formatted_html: Some("<b>hi</b>".into()),
                thread_root: Some("$root:hs".into()),
            })
        );
    }

    #[test]
    fn inbound_3_message_of_the_bot_gives_nothing() {
        assert_eq!(message_input(ROOM, OWN, NOW, &text(OWN)), None);
        // The same event from another sender gives an input, so the sender is the cause.
        assert!(message_input(ROOM, OWN, NOW, &text("@a:hs")).is_some());
    }

    #[test]
    fn inbound_4_other_message_types_give_nothing() {
        let notice = message("@a:hs", json!({"msgtype": "m.notice", "body": "!ping"}));
        assert_eq!(message_input(ROOM, OWN, NOW, &notice), None);
        let image = message(
            "@a:hs",
            json!({"msgtype": "m.image", "body": "!ping", "url": "mxc://hs/abc"}),
        );
        assert_eq!(message_input(ROOM, OWN, NOW, &image), None);
        assert!(message_input(ROOM, OWN, NOW, &text("@a:hs")).is_some());
    }

    #[test]
    fn inbound_5_edit_gives_nothing() {
        let edit = message(
            "@a:hs",
            json!({
                "msgtype": "m.text", "body": "* !ping",
                "m.new_content": {"msgtype": "m.text", "body": "!ping"},
                "m.relates_to": {"rel_type": "m.replace", "event_id": "$t1:hs"},
            }),
        );
        assert_eq!(message_input(ROOM, OWN, NOW, &edit), None);
        assert!(message_input(ROOM, OWN, NOW, &text("@a:hs")).is_some());
    }

    #[test]
    fn inbound_6_reaction_gives_a_reaction_but_not_from_the_bot() {
        assert_eq!(
            reaction_input(ROOM, OWN, NOW, &reaction("@a:hs")),
            Some(the_reaction())
        );
        assert_eq!(reaction_input(ROOM, OWN, NOW, &reaction(OWN)), None);
    }

    #[test]
    fn inbound_7_redaction_gives_a_redaction_from_both_places_but_not_from_the_bot() {
        assert_eq!(
            redaction_input(ROOM, OWN, NOW, &redaction_top("@a:hs")),
            Some(the_redaction())
        );
        assert_eq!(
            redaction_input(ROOM, OWN, NOW, &redaction_content("@a:hs")),
            Some(the_redaction())
        );
        assert_eq!(redaction_input(ROOM, OWN, NOW, &redaction_top(OWN)), None);
    }

    /// The SDK does not read a redaction with no target, so no test can give one to
    /// `redaction_input`, and its `None` for that event has no case.
    #[test]
    fn inbound_7_the_sdk_refuses_a_redaction_without_a_target() {
        let value = event("m.room.redaction", "@a:hs", json!({}));
        assert!(serde_json::from_value::<OriginalSyncRoomRedactionEvent>(value).is_err());
    }

    #[test]
    fn inbound_8_an_event_that_is_not_current_gives_nothing() {
        let at_limit = NOW + LIMIT;
        assert!(message_input(ROOM, OWN, at_limit, &text("@a:hs")).is_some());
        assert!(reaction_input(ROOM, OWN, at_limit, &reaction("@a:hs")).is_some());
        assert!(redaction_input(ROOM, OWN, at_limit, &redaction_top("@a:hs")).is_some());

        let too_late = at_limit + 1;
        assert_eq!(message_input(ROOM, OWN, too_late, &text("@a:hs")), None);
        assert_eq!(
            reaction_input(ROOM, OWN, too_late, &reaction("@a:hs")),
            None
        );
        assert_eq!(
            redaction_input(ROOM, OWN, too_late, &redaction_top("@a:hs")),
            None
        );
    }

    #[test]
    fn inbound_9_the_age_rule_holds_on_both_sides() {
        assert!(is_current(NOW, NOW + LIMIT));
        assert!(!is_current(NOW, NOW + LIMIT + 1));
        assert!(is_current(NOW + LIMIT, NOW));
        assert!(!is_current(NOW + LIMIT + 1, NOW));
        assert!(!is_current(0, u64::MAX));
        assert!(!is_current(u64::MAX, 0));
    }

    #[test]
    fn inbound_10_a_format_that_is_not_html_gives_no_html() {
        let event = message(
            "@a:hs",
            json!({
                "msgtype": "m.text", "body": "!ping",
                "format": "org.example.other", "formatted_body": "*!ping*",
            }),
        );
        assert_eq!(
            message_input(ROOM, OWN, NOW, &event),
            Some(plain_message("!ping"))
        );
    }

    #[test]
    fn inbound_11_a_reply_gives_a_message_with_no_thread_root() {
        let event = message(
            "@a:hs",
            json!({
                "msgtype": "m.text", "body": "!ping",
                "m.relates_to": {"m.in_reply_to": {"event_id": "$t1:hs"}},
            }),
        );
        assert_eq!(
            message_input(ROOM, OWN, NOW, &event),
            Some(plain_message("!ping"))
        );
    }

    #[test]
    fn link_1_down_and_a_sync_that_worked_give_connected() {
        assert_eq!(link_input(false, true), Some(MatrixInput::Connected));
    }

    #[test]
    fn link_2_up_and_a_sync_that_failed_give_disconnected() {
        assert_eq!(link_input(true, false), Some(MatrixInput::Disconnected));
    }

    #[test]
    fn link_3_no_change_gives_nothing() {
        assert_eq!(link_input(true, true), None);
        assert_eq!(link_input(false, false), None);
    }

    /// The JSON of the content of a message or a reaction, or `None` for a redaction.
    fn content_json(action: &MatrixAction) -> Option<Value> {
        let (room, request) = outgoing(action).unwrap();
        assert_eq!(room.as_str(), ROOM);
        match request {
            Outgoing::Message(content) => Some(serde_json::to_value(content).unwrap()),
            Outgoing::Reaction(content) => Some(serde_json::to_value(content).unwrap()),
            Outgoing::Redaction { .. } => None,
        }
    }

    #[test]
    fn outbound_1_message() {
        let action = MatrixAction::Message {
            room: ROOM.into(),
            body: "pong".into(),
        };
        assert_eq!(
            content_json(&action),
            Some(json!({"msgtype": "m.text", "body": "pong"}))
        );
    }

    #[test]
    fn outbound_2_formatted_message() {
        let action = MatrixAction::MessageFormatted {
            room: ROOM.into(),
            plain: "pong".into(),
            html: "<b>pong</b>".into(),
        };
        assert_eq!(
            content_json(&action),
            Some(json!({
                "msgtype": "m.text", "body": "pong",
                "format": "org.matrix.custom.html", "formatted_body": "<b>pong</b>",
            }))
        );
    }

    #[test]
    fn outbound_3_reply() {
        let action = MatrixAction::Reply {
            room: ROOM.into(),
            in_reply_to: "$t1:hs".into(),
            body: "pong".into(),
        };
        assert_eq!(
            content_json(&action),
            Some(json!({
                "msgtype": "m.text", "body": "pong",
                "m.relates_to": {"m.in_reply_to": {"event_id": "$t1:hs"}},
            }))
        );
    }

    #[test]
    fn outbound_4_reaction() {
        let action = MatrixAction::React {
            room: ROOM.into(),
            target: "$t1:hs".into(),
            emoji: "👍".into(),
        };
        assert_eq!(
            content_json(&action),
            Some(json!({"m.relates_to": {
                "rel_type": "m.annotation", "event_id": "$t1:hs", "key": "👍",
            }}))
        );
    }

    #[test]
    fn outbound_5_redaction() {
        let redact = |reason: Option<&str>| MatrixAction::Redact {
            room: ROOM.into(),
            target: "$t1:hs".into(),
            reason: reason.map(str::to_owned),
        };
        let (room, with_reason) = outgoing(&redact(Some("spam"))).unwrap();
        assert_eq!(room.as_str(), ROOM);
        assert!(matches!(
            with_reason,
            Outgoing::Redaction { target, reason: Some(reason) }
                if target.as_str() == "$t1:hs" && reason == "spam"
        ));
        let (_, without_reason) = outgoing(&redact(None)).unwrap();
        assert!(matches!(
            without_reason,
            Outgoing::Redaction { target, reason: None } if target.as_str() == "$t1:hs"
        ));
    }

    /// The five actions, with the given room and event id.
    fn each_action(room: &str, event: &str) -> Vec<MatrixAction> {
        vec![
            MatrixAction::Message {
                room: room.into(),
                body: "x".into(),
            },
            MatrixAction::MessageFormatted {
                room: room.into(),
                plain: "x".into(),
                html: "x".into(),
            },
            MatrixAction::Reply {
                room: room.into(),
                in_reply_to: event.into(),
                body: "x".into(),
            },
            MatrixAction::React {
                room: room.into(),
                target: event.into(),
                emoji: "x".into(),
            },
            MatrixAction::Redact {
                room: room.into(),
                target: event.into(),
                reason: None,
            },
        ]
    }

    #[test]
    fn outbound_6_an_id_that_is_not_valid_gives_an_error() {
        for action in each_action("room", "$t1:hs") {
            assert!(outgoing(&action).is_err(), "{action:?}");
        }
        for action in each_action(ROOM, "event").into_iter().skip(2) {
            assert!(outgoing(&action).is_err(), "{action:?}");
        }
    }

    /// A check of the compiler only, never called: the runtime starts these futures as tasks,
    /// so they must be `Send`.
    #[allow(dead_code)]
    fn the_futures_of_the_client_are_send(
        client: &'static MatrixClient,
        config: &'static MatrixConfig,
        inbound: mpsc::Sender<Input>,
    ) {
        fn is_send<T: Send>(_: T) {}
        is_send(MatrixClient::connect(config));
        is_send(client.run_sync(inbound));
    }

    #[test]
    fn config_1_debug_shows_no_secret() {
        let config = MatrixConfig {
            homeserver_url: "https://hs".into(),
            user_id: OWN.into(),
            device_id: "HERA".into(),
            access_token: "tok-SECRET".into(),
            store_dir: PathBuf::from("store"),
            store_passphrase: "pass-SECRET".into(),
            recovery_key: Some("key-SECRET".into()),
        };
        let text = format!("{config:?}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(text.contains(OWN), "{text}");
    }
}
