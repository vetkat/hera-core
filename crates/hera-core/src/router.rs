use crate::action::{Action, MatrixAction, PropertyOp};
use crate::input::{Input, MatrixInput};
use crate::state::{CommandReg, ConnId, Connection, RouterState};
use hera_proto::frame::FrameError;
use hera_proto::message::{encode_event, encode_response, EncodeError, Event, Request, Response};
use serde_json::Value;
use std::collections::BTreeMap;

/// Pure decision function. Mutates `state`, and performs NO I/O.
///
/// A connection that the result asks to close is no longer in `state` when this returns. So
/// the router handles nothing that such a connection still sends.
pub fn decide(state: &mut RouterState, input: Input) -> Vec<Action> {
    let actions = match input {
        Input::PluginConnected(id) => {
            hera_conn::connect(&mut state.connections, id);
            vec![]
        }
        Input::PluginDisconnected(id) => {
            hera_conn::disconnect(&mut state.connections, id);
            vec![]
        }
        Input::PluginRequest(id, req) => decide_request(state, id, req),
        Input::Matrix(m) => decide_matrix(state, m),
    };
    forget_closed(&mut state.connections, &actions);
    actions
}

/// Removes each connection that `actions` asks to close.
///
/// `hera_conn::forget` does the removal, and Verus proves it: no id that it gets is in the map
/// after the call, and no other connection changes.
fn forget_closed(connections: &mut BTreeMap<ConnId, Connection>, actions: &[Action]) {
    let closed: Vec<ConnId> = actions
        .iter()
        .filter_map(|action| match action {
            Action::CloseConnection(id) => Some(*id),
            _ => None,
        })
        .collect();
    hera_conn::forget(connections, &closed);
}

/// The token rule of `hello`: the core has a token, and the plugin gave the same bytes.
///
/// With no token in the configuration, the rule accepts no `hello`. Without that rule, a
/// `hello` with no token would match the empty one.
fn token_accepted(configured: &[u8], given: &[u8]) -> bool {
    !configured.is_empty() && configured == given
}

/// A plugin id is valid when it is not empty and has no dot.
///
/// A plugin id is the first part of each property key of the plugin. A dot in the id would let
/// plugin `a` reach the keys of plugin `a.b`. Kani proves that the key namespaces of two valid
/// ids that differ have no key in common (`proofs::namespaces_of_two_plugins_are_apart`).
pub(crate) fn valid_plugin_id(id: &[u8]) -> bool {
    !id.is_empty() && !id.contains(&b'.')
}

/// The full key of a plugin: its id, a dot and the key of the plugin.
///
/// It is built without `format!`, so that Kani can check it.
fn namespaced_key(plugin_id: &str, key: &str) -> String {
    let mut full = String::with_capacity(plugin_id.len() + 1 + key.len());
    full.push_str(plugin_id);
    full.push('.');
    full.push_str(key);
    full
}

/// Tells if the key `full` is in the namespace of `plugin_id`: it starts with the id and a dot.
/// Only the proofs and the tests use it: it states the rule that they check.
#[cfg(any(test, kani))]
fn in_namespace(full: &[u8], plugin_id: &[u8]) -> bool {
    full.len() > plugin_id.len()
        && full.starts_with(plugin_id)
        && full.get(plugin_id.len()) == Some(&b'.')
}

/// What to do with a command for one plugin that registered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandVerdict {
    /// The command is not for this room: do nothing.
    Skip,
    /// The command is for admins and the sender is not one: refuse.
    Deny,
    /// Send the command to the plugin.
    Dispatch,
}

/// The rule for one command registration. `in_rooms`: the registration has no list of rooms, or
/// the room of the message is in it. The room check comes before the admin check.
fn command_verdict(in_rooms: bool, admin_only: bool, sender_is_admin: bool) -> CommandVerdict {
    if !in_rooms {
        CommandVerdict::Skip
    } else if admin_only && !sender_is_admin {
        CommandVerdict::Deny
    } else {
        CommandVerdict::Dispatch
    }
}

/// The most characters of `did` in the response that stands in for one that is too large.
const SHORT_DID: usize = 64;

/// The response `r` for the connection `id`.
///
/// A response that is larger than a frame becomes the failure response `response too large`.
/// The plugin chose the text of `did`, so that response carries only the start of it. The
/// connection closes only if the codec cannot encode a response at all.
pub(crate) fn reply(id: u64, r: Response) -> Action {
    let encoded = match encode_response(&r) {
        Err(EncodeError::Frame(FrameError::Oversize)) => {
            // The cut falls between characters: `chars` never splits one.
            let did: String = r
                .did
                .iter()
                .flat_map(|did| did.chars())
                .take(SHORT_DID)
                .collect();
            encode_response(&Response::fail(&did, "response too large"))
        }
        other => other,
    };
    match encoded {
        Ok(bytes) => Action::ToPlugin(id, bytes),
        Err(_) => Action::CloseConnection(id),
    }
}

fn decide_request(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    // A connection that is not in the state is one that the router asked to close, or one that
    // the runtime never announced. The router does nothing for it, for each thing that it sends.
    let Some(conn) = state.connections.get(&id) else {
        return vec![];
    };
    if !conn.authed {
        if req.action != "hello" {
            return vec![Action::CloseConnection(id)];
        }
        return decide_hello(state, id, req);
    }
    decide_authed_request(state, id, req)
}

fn decide_hello(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    let token = req.params.first().and_then(|v| v.as_str()).unwrap_or("");
    let plugin_id = req.params.get(1).and_then(|v| v.as_str()).unwrap_or("");
    // A plugin id is the first segment of each property key (`<plugin_id>.<key>`). A dot in the id
    // would let plugin `a` reach the keys of plugin `a.b`, so the router refuses such an id.
    if !token_accepted(state.plugin_token.as_bytes(), token.as_bytes())
        || !valid_plugin_id(plugin_id.as_bytes())
    {
        return vec![Action::CloseConnection(id)];
    }
    // One connection for each plugin id, and the first one stays: a second process with the same
    // id cannot push a plugin out. The id is free again when its connection ends. Verus proves
    // this step in `hera_conn::claim`.
    if !hera_conn::claim(&mut state.connections, id, plugin_id.to_owned()) {
        return vec![Action::CloseConnection(id)];
    }
    vec![reply(id, Response::ok("hello"))]
}

fn decide_authed_request(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    match req.action.as_str() {
        // `hello` is valid once.
        "hello" => fail(id, "hello", "already authenticated"),
        "subscribe" => {
            // invariant: the connection exists, because decide_request checks `authed` first
            if let Some(c) = state.connections.get_mut(&id) {
                for v in &req.params {
                    if let Some(s) = v.as_str() {
                        c.subscriptions.insert(s.to_owned());
                    }
                }
            }
            vec![reply(id, Response::ok("subscribe"))]
        }
        "unsubscribe" => {
            // invariant: the connection exists, because decide_request checks `authed` first
            if let Some(c) = state.connections.get_mut(&id) {
                for v in &req.params {
                    if let Some(s) = v.as_str() {
                        c.subscriptions.remove(s);
                    }
                }
            }
            vec![reply(id, Response::ok("unsubscribe"))]
        }
        "command" => decide_command_reg(state, id, req),
        "message" => match (str_param(&req, 0), str_param(&req, 1)) {
            (Some(room), Some(body)) => send(
                state,
                id,
                "message",
                MatrixAction::Message {
                    room: room.into(),
                    body: body.into(),
                },
            ),
            _ => fail(id, "message", "expected [room, body]"),
        },
        "message_formatted" => match (str_param(&req, 0), str_param(&req, 1), str_param(&req, 2)) {
            (Some(room), Some(plain), Some(html)) => send(
                state,
                id,
                "message_formatted",
                MatrixAction::MessageFormatted {
                    room: room.into(),
                    plain: plain.into(),
                    html: html.into(),
                },
            ),
            _ => fail(id, "message_formatted", "expected [room, plain, html]"),
        },
        "reply" => match (str_param(&req, 0), str_param(&req, 1), str_param(&req, 2)) {
            (Some(room), Some(event_id), Some(body)) => send(
                state,
                id,
                "reply",
                MatrixAction::Reply {
                    room: room.into(),
                    in_reply_to: event_id.into(),
                    body: body.into(),
                },
            ),
            _ => fail(id, "reply", "expected [room, event_id, body]"),
        },
        "react" => match (str_param(&req, 0), str_param(&req, 1), str_param(&req, 2)) {
            (Some(room), Some(event_id), Some(emoji)) => send(
                state,
                id,
                "react",
                MatrixAction::React {
                    room: room.into(),
                    target: event_id.into(),
                    emoji: emoji.into(),
                },
            ),
            _ => fail(id, "react", "expected [room, event_id, emoji]"),
        },
        "redact" => match (str_param(&req, 0), str_param(&req, 1)) {
            (Some(room), Some(event_id)) => send(
                state,
                id,
                "redact",
                MatrixAction::Redact {
                    room: room.into(),
                    target: event_id.into(),
                    reason: str_param(&req, 2).map(str::to_owned),
                },
            ),
            _ => fail(id, "redact", "expected [room, event_id, reason?]"),
        },
        "rooms" => {
            let rooms: Vec<Value> = state.rooms.iter().cloned().map(Value::from).collect();
            vec![reply(
                id,
                Response::ok("rooms").with("rooms", Value::from(rooms)),
            )]
        }
        "is_admin" => match str_param(&req, 0) {
            Some(user) => vec![reply(
                id,
                Response::ok("is_admin").with("is_admin", Value::from(is_admin(state, user))),
            )],
            None => fail(id, "is_admin", "expected [user_id]"),
        },
        "members" => match str_param(&req, 0) {
            Some(room) => in_allowed_room(
                state,
                id,
                "members",
                room,
                vec![Action::MembersQuery {
                    conn: id,
                    did: "members".into(),
                    room: room.into(),
                }],
            ),
            None => fail(id, "members", "expected [room_id]"),
        },
        "config" => match str_param(&req, 0).and_then(|key| state.config.get(key)) {
            Some(value) => vec![reply(
                id,
                Response::ok("config").with("value", Value::from(value.clone())),
            )],
            None => fail(id, "config", "expected [key] of a configured value"),
        },
        "property" => decide_property(state, id, &req),
        other => vec![reply(id, Response::fail(other, "unknown request"))],
    }
}

/// The string parameter at position `i`, if the request has one.
fn str_param(req: &Request, i: usize) -> Option<&str> {
    req.params.get(i).and_then(Value::as_str)
}

/// The Matrix effect of an outbound request. The caller sends the response: the router does
/// not know if the caller can take the action now.
fn send(state: &RouterState, id: u64, did: &str, action: MatrixAction) -> Vec<Action> {
    let room = room_of(&action).to_owned();
    let actions = vec![Action::Send {
        conn: id,
        did: did.to_owned(),
        action,
    }];
    in_allowed_room(state, id, did, &room, actions)
}

/// The room that a Matrix action is for. Each action has one.
fn room_of(action: &MatrixAction) -> &str {
    match action {
        MatrixAction::Message { room, .. }
        | MatrixAction::MessageFormatted { room, .. }
        | MatrixAction::Reply { room, .. }
        | MatrixAction::React { room, .. }
        | MatrixAction::Redact { room, .. } => room,
    }
}

/// `actions` if `room` is in the list of rooms of the bot. If not, a failure response only.
///
/// Each request that names a room goes through here, so no request reaches a room outside the
/// list.
fn in_allowed_room(
    state: &RouterState,
    id: u64,
    did: &str,
    room: &str,
    actions: Vec<Action>,
) -> Vec<Action> {
    if state.rooms.contains(room) {
        actions
    } else {
        fail(id, did, "room not allowed")
    }
}

/// A failure response, and nothing else.
fn fail(id: u64, did: &str, error: &str) -> Vec<Action> {
    vec![reply(id, Response::fail(did, error))]
}

/// A `property` request: `["get"|"delete", key]`, `["set", key, value]` or `["keys", prefix?]`.
///
/// This function enforces the namespace. Each key and prefix that leaves this function begins
/// with `<plugin_id>.`, where `plugin_id` belongs to the connection. The function never trusts
/// the raw key of the plugin, so a plugin can address only its own keys.
fn decide_property(state: &RouterState, id: u64, req: &Request) -> Vec<Action> {
    let Some(plugin_id) = state
        .connections
        .get(&id)
        .and_then(|c| c.plugin_id.as_deref())
    else {
        return fail(id, "property", "not authenticated");
    };
    let namespaced = |key: &str| namespaced_key(plugin_id, key);
    // A key must not be empty: `<plugin_id>.` is the prefix of the namespace, not a key in it.
    let key = str_param(req, 1).filter(|k| !k.is_empty());
    let op = match (str_param(req, 0), key) {
        (Some("get"), Some(key)) => Some(PropertyOp::Get {
            key: namespaced(key),
        }),
        (Some("delete"), Some(key)) => Some(PropertyOp::Delete {
            key: namespaced(key),
        }),
        (Some("set"), Some(key)) => req.params.get(2).map(|value| PropertyOp::Set {
            key: namespaced(key),
            // The store gets a string as it is, and any other JSON value as its JSON text.
            value: match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
        }),
        (Some("keys"), _) => Some(PropertyOp::Keys {
            prefix: namespaced(str_param(req, 1).unwrap_or("")),
        }),
        _ => None,
    };
    match op {
        Some(op) => vec![Action::Property {
            conn: id,
            did: "property".into(),
            op,
        }],
        None => fail(
            id,
            "property",
            "expected [get|delete, key], [set, key, value] or [keys, prefix?]",
        ),
    }
}

fn decide_command_reg(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    let keyword = match req.params.first().and_then(|v| v.as_str()) {
        Some(k) if !k.is_empty() => k.to_owned(),
        _ => return vec![reply(id, Response::fail("command", "missing keyword"))],
    };
    let opts = req.params.get(1);
    let admin_only = opts
        .and_then(|o| o.get("admin_only"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let rooms = opts
        .and_then(|o| o.get("rooms"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<std::collections::BTreeSet<_>>()
        });
    if let Some(c) = state.connections.get_mut(&id) {
        c.commands.insert(keyword, CommandReg { admin_only, rooms });
    }
    vec![reply(id, Response::ok("command"))]
}

/// The event `ev` for the connection `id`.
///
/// An event that is larger than a frame gives no action: that plugin does not get it, and its
/// connection stays. The connection closes only if the codec cannot encode an event at all.
fn event_to(id: u64, ev: &Event) -> Option<Action> {
    match encode_event(ev) {
        Ok(bytes) => Some(Action::ToPlugin(id, bytes)),
        Err(EncodeError::Frame(FrameError::Oversize)) => None,
        Err(_) => Some(Action::CloseConnection(id)),
    }
}

fn is_admin(state: &RouterState, sender: &str) -> bool {
    state.admins.contains(sender)
}

fn subscribers<'a>(state: &'a RouterState, ev: &'a str) -> impl Iterator<Item = u64> + 'a {
    state
        .connections
        .iter()
        .filter(move |(_, c)| c.authed && c.subscriptions.contains(ev))
        .map(|(id, _)| *id)
}

fn broadcast(state: &RouterState, ev: &str) -> Vec<Action> {
    let event = Event {
        event: ev.into(),
        params: vec![],
    };
    state
        .connections
        .iter()
        .filter(|(_, c)| c.authed)
        .filter_map(|(id, _)| event_to(*id, &event))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn dispatch_command(
    state: &RouterState,
    room: &str,
    sender: &str,
    admin: bool,
    keyword: &str,
    args: &[Value],
    event_id: &str,
) -> Vec<Action> {
    let mut out = Vec::new();
    let mut denied_emitted = false;
    for (id, conn) in &state.connections {
        let Some(reg) = conn.commands.get(keyword) else {
            continue;
        };
        let in_rooms = reg.rooms.as_ref().is_none_or(|rooms| rooms.contains(room));
        match command_verdict(in_rooms, reg.admin_only, admin) {
            CommandVerdict::Skip => continue,
            CommandVerdict::Deny => {
                if !denied_emitted {
                    out.push(Action::Matrix(MatrixAction::Message {
                        room: room.to_owned(),
                        body: "permission denied".into(),
                    }));
                    denied_emitted = true;
                }
                continue;
            }
            CommandVerdict::Dispatch => {}
        }
        let ev = Event {
            event: "COMMAND".into(),
            params: vec![
                keyword.into(),
                room.into(),
                sender.into(),
                Value::from(args.to_vec()),
                event_id.into(),
                admin.into(),
            ],
        };
        out.extend(event_to(*id, &ev));
    }
    out
}

fn decide_matrix(state: &mut RouterState, m: MatrixInput) -> Vec<Action> {
    // The list of rooms is an allow-list: what happens in another room is not the bot's business.
    let room = match &m {
        MatrixInput::Message { room, .. }
        | MatrixInput::Reaction { room, .. }
        | MatrixInput::Redaction { room, .. } => Some(room),
        MatrixInput::Connected | MatrixInput::Disconnected => None,
    };
    if room.is_some_and(|room| !state.rooms.contains(room)) {
        return vec![];
    }
    match m {
        MatrixInput::Message {
            room,
            sender,
            body,
            event_id,
            formatted_html,
            thread_root,
        } => {
            let admin = is_admin(state, &sender);
            let mut out = Vec::new();
            let mut params = vec![
                Value::from(room.clone()),
                Value::from(sender.clone()),
                Value::from(body.clone()),
                Value::from(event_id.clone()),
                Value::from(admin),
            ];
            params.push(formatted_html.map(Value::from).unwrap_or(Value::Null));
            params.push(thread_root.map(Value::from).unwrap_or(Value::Null));
            let msg_ev = Event {
                event: "MESSAGE".into(),
                params,
            };
            for id in subscribers(state, "MESSAGE").collect::<Vec<_>>() {
                out.extend(event_to(id, &msg_ev));
            }
            // An empty prefix turns commands off: it would make each message a command.
            let command = Some(state.command_prefix.as_str())
                .filter(|prefix| !prefix.is_empty())
                .and_then(|prefix| body.strip_prefix(prefix));
            if let Some(rest) = command {
                let mut it = rest.split_whitespace();
                if let Some(keyword) = it.next() {
                    let args: Vec<Value> = it.map(|a| Value::from(a.to_owned())).collect();
                    out.extend(dispatch_command(
                        state, &room, &sender, admin, keyword, &args, &event_id,
                    ));
                }
            }
            out
        }
        MatrixInput::Reaction {
            room,
            sender,
            target_event_id,
            emoji,
        } => {
            let admin = is_admin(state, &sender);
            let ev = Event {
                event: "REACTION".into(),
                params: vec![
                    room.into(),
                    sender.into(),
                    target_event_id.into(),
                    emoji.into(),
                    admin.into(),
                ],
            };
            subscribers(state, "REACTION")
                .collect::<Vec<_>>()
                .iter()
                .filter_map(|id| event_to(*id, &ev))
                .collect()
        }
        MatrixInput::Redaction {
            room,
            sender,
            redacted_event_id,
        } => {
            let ev = Event {
                event: "REDACTION".into(),
                params: vec![room.into(), sender.into(), redacted_event_id.into()],
            };
            subscribers(state, "REDACTION")
                .collect::<Vec<_>>()
                .iter()
                .filter_map(|id| event_to(*id, &ev))
                .collect()
        }
        MatrixInput::Connected => broadcast(state, "CONNECT"),
        MatrixInput::Disconnected => broadcast(state, "DISCONNECT"),
    }
}

// Run with `cargo kani -p hera-core`. CI does this, see docs/verification.md. Each harness
// checks one small function for each input within its bound. The tests below show that `decide`
// uses these functions. `the_safety_rules_hold_in_every_reachable_state` checks the rules on
// `decide` itself.
#[cfg(kani)]
mod proofs {
    use super::*;

    /// `valid_plugin_id` is exactly "not empty and no dot", for each id of 0 to 4 bytes.
    #[kani::proof]
    #[kani::unwind(6)]
    fn a_valid_plugin_id_is_not_empty_and_has_no_dot() {
        let bytes: [u8; 4] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let id = &bytes[..len];
        let mut has_dot = false;
        let mut i = 0;
        while i < len {
            has_dot |= bytes[i] == b'.';
            i += 1;
        }
        assert!(valid_plugin_id(id) == (len > 0 && !has_dot));
    }

    /// The rule accepts a token exactly when the configured token is not empty and the given
    /// token has the same length and the same bytes. Tokens of 0 to 4 bytes of any value.
    #[kani::proof]
    #[kani::unwind(6)]
    fn a_token_is_accepted_only_when_it_is_set_and_equal() {
        let (configured, given): ([u8; 4], [u8; 4]) = (kani::any(), kani::any());
        let (lc, lg): (usize, usize) = (kani::any(), kani::any());
        kani::assume(lc <= 4 && lg <= 4);
        let mut same = lc == lg;
        let mut i = 0;
        while i < lc && i < lg {
            same &= configured[i] == given[i];
            i += 1;
        }
        assert!(token_accepted(&configured[..lc], &given[..lg]) == (lc > 0 && same));
    }

    /// No key is in the namespaces of two valid plugin ids that differ. So a key or a prefix
    /// that the router builds for one plugin never names a key of another plugin.
    /// Ids of 1 to 4 bytes and keys of 0 to 8 bytes, of any value.
    #[kani::proof]
    #[kani::unwind(10)]
    fn namespaces_of_two_plugins_are_apart() {
        let (a, b): ([u8; 4], [u8; 4]) = (kani::any(), kani::any());
        let full: [u8; 8] = kani::any();
        let (la, lb, lf): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(la <= 4 && lb <= 4 && lf <= 8);
        let (a, b, full) = (&a[..la], &b[..lb], &full[..lf]);
        kani::assume(valid_plugin_id(a) && valid_plugin_id(b) && a != b);
        assert!(!(in_namespace(full, a) && in_namespace(full, b)));
    }

    /// A printable ASCII byte: text of such bytes is valid UTF-8 with no check.
    fn ascii() -> u8 {
        let byte: u8 = kani::any();
        kani::assume((0x20..0x7f).contains(&byte));
        byte
    }

    /// `namespaced_key` gives the id, a dot and the key: a key in the namespace of the id.
    /// Ids and keys of 0 to 2 printable ASCII bytes.
    #[kani::proof]
    #[kani::unwind(8)]
    fn a_namespaced_key_is_in_the_namespace_of_its_plugin() {
        let (p, k) = ([ascii(), ascii()], [ascii(), ascii()]);
        let (lp, lk): (usize, usize) = (kani::any(), kani::any());
        kani::assume(lp <= 2 && lk <= 2);
        let (Ok(plugin_id), Ok(key)) = (
            core::str::from_utf8(&p[..lp]),
            core::str::from_utf8(&k[..lk]),
        ) else {
            // Printable ASCII is valid UTF-8, so this branch is never taken.
            assert!(false);
            return;
        };
        let full = namespaced_key(plugin_id, key);
        let full = full.as_bytes();
        assert!(full.len() == lp + 1 + lk);
        assert!(in_namespace(full, &p[..lp]));
        assert!(&full[lp + 1..] == &k[..lk]);
    }

    /// A command for admins is never sent when the sender is not an admin, and a command
    /// outside its rooms gives nothing, also no refusal. All 8 inputs.
    #[kani::proof]
    fn a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin() {
        let (in_rooms, admin_only, sender_is_admin): (bool, bool, bool) =
            (kani::any(), kani::any(), kani::any());
        let verdict = command_verdict(in_rooms, admin_only, sender_is_admin);
        if admin_only && !sender_is_admin {
            assert!(verdict != CommandVerdict::Dispatch);
        }
        if !in_rooms {
            assert!(verdict == CommandVerdict::Skip);
        }
        if in_rooms && (sender_is_admin || !admin_only) {
            assert!(verdict == CommandVerdict::Dispatch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{Action, MatrixAction, PropertyOp};
    use crate::input::{Input, MatrixInput};
    use crate::state::RouterState;
    use hera_proto::message::Request;
    use serde_json::json;

    fn req(action: &str, params: Vec<serde_json::Value>) -> Request {
        Request {
            action: action.into(),
            params,
        }
    }
    fn state_with_token(t: &str) -> RouterState {
        RouterState {
            plugin_token: t.into(),
            command_prefix: "!".into(),
            rooms: ["!r:hs".to_owned()].into(),
            ..Default::default()
        }
    }

    #[test]
    fn connect_registers_an_unauthed_connection() {
        let mut s = state_with_token("secret");
        let actions = decide(&mut s, Input::PluginConnected(1));
        assert!(actions.is_empty());
        assert!(s.connections.contains_key(&1));
        assert!(!s.connections[&1].authed);
    }

    #[test]
    fn first_frame_must_be_hello() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = decide(&mut s, Input::PluginRequest(1, req("rooms", vec![])));
        assert!(matches!(a.as_slice(), [Action::CloseConnection(1)]));
    }

    #[test]
    fn hello_with_good_token_authenticates() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = decide(
            &mut s,
            Input::PluginRequest(
                1,
                req("hello", vec![json!("secret"), json!("ping"), json!("0.1")]),
            ),
        );
        assert!(s.connections[&1].authed);
        assert_eq!(s.connections[&1].plugin_id.as_deref(), Some("ping"));
        assert_eq!(a.len(), 1);
        assert!(matches!(a[0], Action::ToPlugin(1, _)));
    }

    #[test]
    fn hello_with_bad_token_closes() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = decide(
            &mut s,
            Input::PluginRequest(
                1,
                req("hello", vec![json!("WRONG"), json!("ping"), json!("0.1")]),
            ),
        );
        assert!(matches!(a.as_slice(), [Action::CloseConnection(1)]));
        assert!(!s.connections.contains_key(&1));
    }

    #[test]
    fn disconnect_cleans_up() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        decide(&mut s, Input::PluginDisconnected(1));
        assert!(!s.connections.contains_key(&1));
    }

    fn authed(s: &mut RouterState, id: u64) {
        decide(s, Input::PluginConnected(id));
        decide(
            s,
            Input::PluginRequest(
                id,
                Request {
                    action: "hello".into(),
                    params: vec![json!("secret"), json!("ping"), json!("0.1")],
                },
            ),
        );
    }

    #[test]
    fn subscribe_records_event_types() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let sub_a = decide(
            &mut s,
            Input::PluginRequest(
                1,
                req("subscribe", vec![json!("MESSAGE"), json!("COMMAND")]),
            ),
        );
        assert_eq!(sub_a.len(), 1);
        assert!(matches!(sub_a[0], Action::ToPlugin(1, _)));
        let subs = &s.connections[&1].subscriptions;
        assert!(subs.contains("MESSAGE") && subs.contains("COMMAND"));
        let unsub_a = decide(
            &mut s,
            Input::PluginRequest(1, req("unsubscribe", vec![json!("MESSAGE")])),
        );
        assert_eq!(unsub_a.len(), 1);
        assert!(matches!(unsub_a[0], Action::ToPlugin(1, _)));
        assert!(!s.connections[&1].subscriptions.contains("MESSAGE"));
    }

    #[test]
    fn command_with_no_keyword_returns_fail() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = decide(&mut s, Input::PluginRequest(1, req("command", vec![])));
        assert_eq!(a.len(), 1);
        assert!(matches!(a[0], Action::ToPlugin(1, _)));
        assert!(s.connections[&1].commands.is_empty());
    }

    #[test]
    fn command_registers_keyword_with_admin_flag() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(
                1,
                req(
                    "command",
                    vec![json!("deploy"), json!({"admin_only": true})],
                ),
            ),
        );
        let reg = &s.connections[&1].commands["deploy"];
        assert!(reg.admin_only);
    }

    fn subscribe(s: &mut RouterState, id: u64, ev: &str) {
        decide(
            s,
            Input::PluginRequest(id, req("subscribe", vec![json!(ev)])),
        );
    }
    fn msg(room: &str, sender: &str, body: &str) -> Input {
        Input::Matrix(MatrixInput::Message {
            room: room.into(),
            sender: sender.into(),
            body: body.into(),
            event_id: "$e".into(),
            formatted_html: None,
            thread_root: None,
        })
    }

    #[test]
    fn message_fans_out_to_message_subscribers() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        subscribe(&mut s, 1, "MESSAGE");
        let actions = decide(&mut s, msg("!r:hs", "@u:hs", "hello"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], Action::ToPlugin(1, _)));
    }

    #[test]
    fn prefixed_message_dispatches_command_to_registrant() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(1, req("command", vec![json!("ping")])),
        );
        let actions = decide(&mut s, msg("!r:hs", "@u:hs", "!ping now"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], Action::ToPlugin(1, _)));
    }

    #[test]
    fn admin_only_command_denied_for_nonadmin() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(
                1,
                req(
                    "command",
                    vec![json!("deploy"), json!({"admin_only": true})],
                ),
            ),
        );
        let actions = decide(&mut s, msg("!r:hs", "@stranger:hs", "!deploy"));
        assert!(matches!(
            actions.as_slice(),
            [Action::Matrix(crate::action::MatrixAction::Message { .. })]
        ));
    }

    #[test]
    fn admin_only_command_allowed_for_admin() {
        let mut s = state_with_token("secret");
        s.admins.insert("@boss:hs".into());
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(
                1,
                req(
                    "command",
                    vec![json!("deploy"), json!({"admin_only": true})],
                ),
            ),
        );
        let actions = decide(&mut s, msg("!r:hs", "@boss:hs", "!deploy prod"));
        assert!(matches!(actions.as_slice(), [Action::ToPlugin(1, _)]));
    }

    // ---- T8: outbound requests, queries, namespaced property ops ----

    fn response(a: &Action) -> serde_json::Value {
        match a {
            Action::ToPlugin(_, bytes) => match hera_proto::frame::decode_frame(bytes) {
                Ok(Some((json, _))) => serde_json::from_str(&json).unwrap_or(json!(null)),
                _ => json!(null),
            },
            _ => json!(null),
        }
    }

    /// The Matrix action of a send that a plugin asked for.
    fn send_of(action: &Action) -> Option<&MatrixAction> {
        match action {
            Action::Send { action, .. } => Some(action),
            _ => None,
        }
    }

    fn request(
        s: &mut RouterState,
        id: u64,
        action: &str,
        params: Vec<serde_json::Value>,
    ) -> Vec<Action> {
        decide(s, Input::PluginRequest(id, req(action, params)))
    }

    #[test]
    fn message_request_emits_matrix_action() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = request(&mut s, 1, "message", vec![json!("!r:hs"), json!("hi")]);
        // The runtime sends the response: `ok` when the action is in its queue.
        assert_eq!(a.len(), 1);
        assert!(matches!(&a[0], Action::Send { conn: 1, did, .. } if did == "message"));
        assert_eq!(
            send_of(&a[0]),
            Some(&MatrixAction::Message {
                room: "!r:hs".into(),
                body: "hi".into()
            })
        );
    }

    #[test]
    fn message_formatted_reply_react_emit_their_actions() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = request(
            &mut s,
            1,
            "message_formatted",
            vec![json!("!r:hs"), json!("hi"), json!("<b>hi</b>")],
        );
        assert_eq!(
            send_of(&a[0]),
            Some(&MatrixAction::MessageFormatted {
                room: "!r:hs".into(),
                plain: "hi".into(),
                html: "<b>hi</b>".into()
            })
        );
        let a = request(
            &mut s,
            1,
            "reply",
            vec![json!("!r:hs"), json!("$e"), json!("pong")],
        );
        assert_eq!(
            send_of(&a[0]),
            Some(&MatrixAction::Reply {
                room: "!r:hs".into(),
                in_reply_to: "$e".into(),
                body: "pong".into()
            })
        );
        let a = request(
            &mut s,
            1,
            "react",
            vec![json!("!r:hs"), json!("$e"), json!("👍")],
        );
        assert_eq!(
            send_of(&a[0]),
            Some(&MatrixAction::React {
                room: "!r:hs".into(),
                target: "$e".into(),
                emoji: "👍".into()
            })
        );
        assert!(matches!(&a[..], [Action::Send { conn: 1, did, .. }] if did == "react"));
    }

    #[test]
    fn redact_reason_is_optional() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = request(&mut s, 1, "redact", vec![json!("!r:hs"), json!("$e")]);
        assert_eq!(
            send_of(&a[0]),
            Some(&MatrixAction::Redact {
                room: "!r:hs".into(),
                target: "$e".into(),
                reason: None
            })
        );
        let a = request(
            &mut s,
            1,
            "redact",
            vec![json!("!r:hs"), json!("$e"), json!("spam")],
        );
        assert_eq!(
            send_of(&a[0]),
            Some(&MatrixAction::Redact {
                room: "!r:hs".into(),
                target: "$e".into(),
                reason: Some("spam".into())
            })
        );
    }

    #[test]
    fn outbound_request_with_bad_params_fails_without_a_matrix_action() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        for (action, params) in [
            ("message", vec![json!("!r:hs")]),
            ("message", vec![json!("!r:hs"), json!(7)]),
            ("message_formatted", vec![json!("!r:hs"), json!("hi")]),
            ("reply", vec![json!("!r:hs"), json!("$e")]),
            ("react", vec![]),
            ("redact", vec![json!("!r:hs")]),
            ("members", vec![]),
        ] {
            let a = request(&mut s, 1, action, params);
            assert_eq!(a.len(), 1, "{action}");
            let r = response(&a[0]);
            assert_eq!(r["did"], json!(action));
            assert_eq!(r["success"], json!(false));
            // The request is known: the failure is about its parameters.
            assert_ne!(r["error"], json!("unknown request"), "{action}");
        }
    }

    #[test]
    fn rooms_query_answers_from_state() {
        let mut s = state_with_token("secret");
        s.rooms.clear();
        s.rooms.insert("!a:hs".into());
        s.rooms.insert("!b:hs".into());
        authed(&mut s, 1);
        let a = request(&mut s, 1, "rooms", vec![]);
        assert_eq!(a.len(), 1);
        assert_eq!(
            response(&a[0]),
            json!({"did": "rooms", "success": true, "rooms": ["!a:hs", "!b:hs"]})
        );
    }

    #[test]
    fn is_admin_query_answers_from_state() {
        let mut s = state_with_token("secret");
        s.admins.insert("@boss:hs".into());
        authed(&mut s, 1);
        let a = request(&mut s, 1, "is_admin", vec![json!("@boss:hs")]);
        assert_eq!(a.len(), 1);
        assert_eq!(
            response(&a[0]),
            json!({"did": "is_admin", "success": true, "is_admin": true})
        );
        let a = request(&mut s, 1, "is_admin", vec![json!("@nobody:hs")]);
        assert_eq!(response(&a[0])["is_admin"], json!(false));
        let a = request(&mut s, 1, "is_admin", vec![]);
        assert_eq!(response(&a[0])["success"], json!(false));
    }

    #[test]
    fn members_emits_a_query_for_the_runtime() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = request(&mut s, 1, "members", vec![json!("!r:hs")]);
        assert_eq!(
            a,
            vec![Action::MembersQuery {
                conn: 1,
                did: "members".into(),
                room: "!r:hs".into()
            }]
        );
    }

    #[test]
    fn config_answers_from_state_or_fails() {
        let mut s = state_with_token("secret");
        s.config.insert("nick".into(), "hera".into());
        authed(&mut s, 1);
        let a = request(&mut s, 1, "config", vec![json!("nick")]);
        assert_eq!(
            response(&a[0]),
            json!({"did": "config", "success": true, "value": "hera"})
        );
        let a = request(&mut s, 1, "config", vec![json!("absent")]);
        assert_eq!(response(&a[0])["success"], json!(false));
        let a = request(&mut s, 1, "config", vec![]);
        assert_eq!(response(&a[0])["success"], json!(false));
    }

    #[test]
    fn property_set_is_namespaced_to_plugin_id() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1); // plugin_id = "ping"
        let a = request(
            &mut s,
            1,
            "property",
            vec![json!("set"), json!("count"), json!("3")],
        );
        assert_eq!(
            a,
            vec![Action::Property {
                conn: 1,
                did: "property".into(),
                op: PropertyOp::Set {
                    key: "ping.count".into(),
                    value: "3".into()
                }
            }]
        );
    }

    #[test]
    fn property_set_stores_a_non_string_value_as_json_text() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = request(
            &mut s,
            1,
            "property",
            vec![json!("set"), json!("n"), json!({"a": 1})],
        );
        assert_eq!(
            a,
            vec![Action::Property {
                conn: 1,
                did: "property".into(),
                op: PropertyOp::Set {
                    key: "ping.n".into(),
                    value: r#"{"a":1}"#.into()
                }
            }]
        );
    }

    #[test]
    fn property_get_delete_keys_are_namespaced() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let op = |a: Vec<Action>| match a.into_iter().next() {
            Some(Action::Property { conn: 1, op, .. }) => Some(op),
            _ => None,
        };
        let a = request(&mut s, 1, "property", vec![json!("get"), json!("count")]);
        assert_eq!(
            op(a),
            Some(PropertyOp::Get {
                key: "ping.count".into()
            })
        );
        let a = request(&mut s, 1, "property", vec![json!("delete"), json!("count")]);
        assert_eq!(
            op(a),
            Some(PropertyOp::Delete {
                key: "ping.count".into()
            })
        );
        let a = request(&mut s, 1, "property", vec![json!("keys"), json!("co")]);
        assert_eq!(
            op(a),
            Some(PropertyOp::Keys {
                prefix: "ping.co".into()
            })
        );
        // No prefix lists all keys of this plugin, and only of this plugin.
        let a = request(&mut s, 1, "property", vec![json!("keys")]);
        assert_eq!(
            op(a),
            Some(PropertyOp::Keys {
                prefix: "ping.".into()
            })
        );
    }

    #[test]
    fn property_key_cannot_escape_the_namespace() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        // A key that names another plugin still lands under this plugin's prefix.
        for key in ["other.secret", ".other.secret", "../other", ""] {
            for verb in ["get", "set", "delete", "keys"] {
                let a = request(
                    &mut s,
                    1,
                    "property",
                    vec![json!(verb), json!(key), json!("v")],
                );
                for action in &a {
                    if let Action::Property { op, .. } = action {
                        let k = match op {
                            PropertyOp::Get { key }
                            | PropertyOp::Set { key, .. }
                            | PropertyOp::Delete { key } => key,
                            PropertyOp::Keys { prefix } => prefix,
                        };
                        assert!(k.starts_with("ping."), "{verb} {key:?} gave {k:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn property_with_bad_op_or_empty_key_fails() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        for params in [
            vec![],
            vec![json!("frobnicate"), json!("k")],
            vec![json!("get")],
            vec![json!("get"), json!("")],
            vec![json!("set"), json!("k")],
            vec![json!("set"), json!(""), json!("v")],
            vec![json!("delete"), json!(3)],
        ] {
            let a = request(&mut s, 1, "property", params.clone());
            assert_eq!(a.len(), 1, "{params:?}");
            let r = response(&a[0]);
            assert_eq!(r["did"], json!("property"), "{params:?}");
            assert_eq!(r["success"], json!(false), "{params:?}");
            assert_ne!(r["error"], json!("unknown request"), "{params:?}");
        }
    }

    #[test]
    fn hello_rejects_a_plugin_id_with_a_dot() {
        // "a" with key "b.x" and "a.b" with key "x" would share the key "a.b.x".
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = request(
            &mut s,
            1,
            "hello",
            vec![json!("secret"), json!("a.b"), json!("0.1")],
        );
        assert_eq!(a, vec![Action::CloseConnection(1)]);
        assert!(!s.connections.contains_key(&1));
    }

    // ---- Protocol hardening (docs/designs/protocol-hardening.md): connections ----

    fn hello(s: &mut RouterState, id: u64, token: &str, plugin: &str) -> Vec<Action> {
        request(
            s,
            id,
            "hello",
            vec![json!(token), json!(plugin), json!("0.1")],
        )
    }

    fn is_authed(s: &RouterState, id: u64) -> bool {
        s.connections.get(&id).map(|c| c.authed).unwrap_or(false)
    }

    #[test]
    fn a_second_connection_with_the_same_plugin_id_is_refused() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(&mut s, Input::PluginConnected(2));
        let a = hello(&mut s, 2, "secret", "ping");
        assert_eq!(a, vec![Action::CloseConnection(2)]);
        assert!(!s.connections.contains_key(&2));
        // The first connection is as it was.
        assert!(is_authed(&s, 1));
        assert_eq!(s.connections[&1].plugin_id.as_deref(), Some("ping"));
    }

    #[test]
    fn a_plugin_id_is_free_again_when_its_connection_ends() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(&mut s, Input::PluginDisconnected(1));
        decide(&mut s, Input::PluginConnected(2));
        let a = hello(&mut s, 2, "secret", "ping");
        assert!(matches!(a.as_slice(), [Action::ToPlugin(2, _)]));
        assert!(is_authed(&s, 2));
    }

    #[test]
    fn a_plugin_with_another_id_stays_connected() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(&mut s, Input::PluginConnected(2));
        let a = hello(&mut s, 2, "secret", "pong");
        assert!(matches!(a.as_slice(), [Action::ToPlugin(2, _)]));
        assert!(is_authed(&s, 1) && is_authed(&s, 2));
    }

    #[test]
    fn a_connection_is_forgotten_when_the_router_closes_it() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        assert_eq!(
            hello(&mut s, 1, "WRONG", "ping"),
            vec![Action::CloseConnection(1)]
        );
        assert!(!s.connections.contains_key(&1));
        decide(&mut s, Input::PluginConnected(2));
        assert_eq!(
            request(&mut s, 2, "rooms", vec![]),
            vec![Action::CloseConnection(2)]
        );
        assert!(!s.connections.contains_key(&2));
    }

    #[test]
    fn a_request_after_the_close_gives_no_action() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        hello(&mut s, 1, "WRONG", "ping");
        assert!(hello(&mut s, 1, "secret", "ping").is_empty());
        assert!(s.connections.is_empty());
    }

    #[test]
    fn a_hello_after_the_close_does_not_replace_a_plugin() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(&mut s, Input::PluginConnected(2));
        hello(&mut s, 2, "WRONG", "ping");
        assert!(hello(&mut s, 2, "secret", "ping").is_empty());
        assert!(is_authed(&s, 1));
        assert!(!s.connections.contains_key(&2));
    }

    #[test]
    fn a_request_of_an_unknown_connection_gives_no_action() {
        let mut s = state_with_token("secret");
        assert!(request(&mut s, 9, "rooms", vec![]).is_empty());
        assert!(hello(&mut s, 9, "secret", "ping").is_empty());
        assert!(s.connections.is_empty());
    }

    #[test]
    fn a_second_hello_is_refused_and_the_connection_stays() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = hello(&mut s, 1, "secret", "other");
        assert_eq!(a.len(), 1);
        assert_eq!(
            response(&a[0]),
            json!({"did": "hello", "success": false, "error": "already authenticated"})
        );
        assert!(is_authed(&s, 1));
        assert_eq!(s.connections[&1].plugin_id.as_deref(), Some("ping"));
    }

    // ---- Protocol hardening: the list of rooms ----

    fn reaction(room: &str) -> Input {
        Input::Matrix(MatrixInput::Reaction {
            room: room.into(),
            sender: "@u:hs".into(),
            target_event_id: "$e".into(),
            emoji: "👍".into(),
        })
    }

    fn redaction(room: &str) -> Input {
        Input::Matrix(MatrixInput::Redaction {
            room: room.into(),
            sender: "@u:hs".into(),
            redacted_event_id: "$e".into(),
        })
    }

    /// A state with one plugin that gets each event type and has the command `ping`.
    fn listening() -> RouterState {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        request(
            &mut s,
            1,
            "subscribe",
            vec![json!("MESSAGE"), json!("REACTION"), json!("REDACTION")],
        );
        request(&mut s, 1, "command", vec![json!("ping")]);
        s
    }

    #[test]
    fn events_of_a_room_outside_the_list_give_no_action() {
        let mut s = listening();
        assert!(decide(&mut s, msg("!other:hs", "@u:hs", "!ping")).is_empty());
        assert!(decide(&mut s, reaction("!other:hs")).is_empty());
        assert!(decide(&mut s, redaction("!other:hs")).is_empty());
    }

    #[test]
    fn events_of_a_room_in_the_list_give_their_actions() {
        let mut s = listening();
        // The MESSAGE event and the COMMAND event.
        assert_eq!(decide(&mut s, msg("!r:hs", "@u:hs", "!ping")).len(), 2);
        assert_eq!(decide(&mut s, reaction("!r:hs")).len(), 1);
        assert_eq!(decide(&mut s, redaction("!r:hs")).len(), 1);
    }

    fn room_requests(room: &str) -> Vec<(&'static str, Vec<serde_json::Value>)> {
        vec![
            ("message", vec![json!(room), json!("hi")]),
            (
                "message_formatted",
                vec![json!(room), json!("hi"), json!("<b>hi</b>")],
            ),
            ("reply", vec![json!(room), json!("$e"), json!("hi")]),
            ("react", vec![json!(room), json!("$e"), json!("👍")]),
            ("redact", vec![json!(room), json!("$e")]),
            ("members", vec![json!(room)]),
        ]
    }

    #[test]
    fn requests_for_a_room_outside_the_list_are_refused() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        for (action, params) in room_requests("!other:hs") {
            let a = request(&mut s, 1, action, params);
            assert_eq!(a.len(), 1, "{action}");
            assert_eq!(
                response(&a[0]),
                json!({"did": action, "success": false, "error": "room not allowed"}),
                "{action}"
            );
        }
    }

    #[test]
    fn requests_for_a_room_in_the_list_give_their_actions() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        for (action, params) in room_requests("!r:hs") {
            let a = request(&mut s, 1, action, params);
            assert!(
                matches!(
                    a.first(),
                    Some(Action::Send { .. } | Action::MembersQuery { .. })
                ),
                "{action}"
            );
        }
    }

    #[test]
    fn wrong_parameters_keep_their_error_when_no_room_is_allowed() {
        let mut s = state_with_token("secret");
        s.rooms.clear();
        authed(&mut s, 1);
        let a = request(&mut s, 1, "message", vec![]);
        assert_eq!(a.len(), 1);
        assert_eq!(
            response(&a[0]),
            json!({"did": "message", "success": false, "error": "expected [room, body]"})
        );
    }

    // ---- Protocol hardening: the command prefix ----

    #[test]
    fn an_empty_command_prefix_turns_commands_off() {
        let mut s = listening();
        s.command_prefix = String::new();
        let a = decide(&mut s, msg("!r:hs", "@u:hs", "ping"));
        // The MESSAGE event only: no COMMAND event.
        assert_eq!(a.len(), 1);
    }

    // ---- Protocol hardening: a response or an event that is larger than a frame ----

    /// The bytes of the response to an unknown request, without its name:
    /// `{"did":"` and `","success":false,"error":"unknown request"}`.
    const UNKNOWN_REQUEST_OVERHEAD: usize = 52;

    #[test]
    fn the_largest_response_that_fits_is_sent() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let name = "a".repeat(hera_proto::frame::MAX_FRAME - UNKNOWN_REQUEST_OVERHEAD);
        let a = request(&mut s, 1, &name, vec![]);
        assert_eq!(a.len(), 1);
        assert_eq!(response(&a[0])["error"], json!("unknown request"));
    }

    #[test]
    fn a_response_that_is_too_large_becomes_a_short_failure_response() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        // One byte more than fits. Byte 64 of the name is inside a character of two bytes, so a
        // cut at a byte index would not be a cut between characters.
        let tail = (hera_proto::frame::MAX_FRAME - UNKNOWN_REQUEST_OVERHEAD + 1 - 63) / 2;
        let name = format!("{}{}", "a".repeat(63), "é".repeat(tail));
        assert_eq!(
            name.len(),
            hera_proto::frame::MAX_FRAME - UNKNOWN_REQUEST_OVERHEAD + 1
        );
        let a = request(&mut s, 1, &name, vec![]);
        assert_eq!(a.len(), 1);
        assert_eq!(
            response(&a[0]),
            json!({
                "did": format!("{}é", "a".repeat(63)),
                "success": false,
                "error": "response too large"
            })
        );
        assert!(is_authed(&s, 1));
    }

    #[test]
    fn an_event_that_is_too_large_is_dropped_and_the_connection_stays() {
        let mut s = listening();
        let body = "a".repeat(hera_proto::frame::MAX_FRAME);
        let a = decide(&mut s, msg("!r:hs", "@u:hs", &body));
        assert!(a.is_empty());
        assert!(is_authed(&s, 1));
    }

    // ---- The router uses the proved functions (docs/designs/proofs.md) ----

    #[test]
    fn with_no_token_in_the_configuration_no_hello_is_accepted() {
        for params in [
            vec![],
            vec![json!("")],
            vec![json!(""), json!("a")],
            vec![json!(null), json!("a")],
            vec![json!("secret"), json!("a")],
        ] {
            let mut s = state_with_token("");
            decide(&mut s, Input::PluginConnected(1));
            let actions = decide(&mut s, Input::PluginRequest(1, req("hello", params)));
            assert_eq!(actions, vec![Action::CloseConnection(1)]);
            assert!(s.connections.is_empty());
        }
    }

    #[test]
    fn a_command_with_rooms_is_sent_only_in_its_rooms_and_gives_no_refusal_outside() {
        let mut s = state_with_token("secret");
        s.rooms.insert("!other:hs".into());
        authed(&mut s, 1);
        let opts = json!({"admin_only": true, "rooms": ["!r:hs"]});
        request(&mut s, 1, "command", vec![json!("deploy"), opts]);
        s.admins.insert("@boss:hs".into());

        // In its room, from an admin: the plugin gets the command.
        let sent = decide(&mut s, msg("!r:hs", "@boss:hs", "!deploy"));
        assert_eq!(sent.len(), 1);
        assert_eq!(response(&sent[0])["event"], json!("COMMAND"));
        // In its room, from another user: one refusal.
        let denied = decide(&mut s, msg("!r:hs", "@stranger:hs", "!deploy"));
        assert!(matches!(
            denied.as_slice(),
            [Action::Matrix(crate::action::MatrixAction::Message { .. })]
        ));
        // In another room: nothing, from an admin and from another user.
        assert!(decide(&mut s, msg("!other:hs", "@boss:hs", "!deploy")).is_empty());
        assert!(decide(&mut s, msg("!other:hs", "@stranger:hs", "!deploy")).is_empty());
    }

    #[test]
    fn link_events_go_only_to_authenticated_connections() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(&mut s, Input::PluginConnected(2));
        for (input, name) in [
            (MatrixInput::Connected, "CONNECT"),
            (MatrixInput::Disconnected, "DISCONNECT"),
        ] {
            let actions = decide(&mut s, Input::Matrix(input));
            assert_eq!(actions.len(), 1);
            assert!(matches!(&actions[0], Action::ToPlugin(1, _)));
            assert_eq!(response(&actions[0])["event"], json!(name));
        }
    }

    // ---- Every reachable state (docs/designs/proofs.md) ----

    /// The inputs of the walk below, for three connections, two valid plugin ids and a right and
    /// a wrong token. Not in the list: a redaction, `unsubscribe`, the other requests for a room
    /// and `property` with `delete`.
    fn alphabet() -> Vec<Input> {
        let mut inputs = Vec::new();
        for id in 1..=3 {
            inputs.push(Input::PluginConnected(id));
            inputs.push(Input::PluginDisconnected(id));
            for token in ["secret", "WRONG"] {
                for plugin in ["a", "b", "a.b", ""] {
                    let params = vec![json!(token), json!(plugin), json!("0.1")];
                    inputs.push(Input::PluginRequest(id, req("hello", params)));
                }
            }
            let requests = [
                ("rooms", vec![]),
                ("subscribe", vec![json!("MESSAGE")]),
                ("command", vec![json!("go"), json!({"admin_only": true})]),
                ("message", vec![json!("!r:hs"), json!("hi")]),
                ("members", vec![json!("!r:hs")]),
                ("message", vec![json!("!other:hs"), json!("hi")]),
                ("members", vec![json!("!other:hs")]),
                ("property", vec![json!("get"), json!("k")]),
                ("property", vec![json!("set"), json!("b.k"), json!(1)]),
                ("property", vec![json!("keys")]),
            ];
            for (action, params) in requests {
                inputs.push(Input::PluginRequest(id, req(action, params)));
            }
        }
        inputs.push(msg("!r:hs", "@boss:hs", "!go"));
        inputs.push(msg("!r:hs", "@user:hs", "!go"));
        inputs.push(msg("!other:hs", "@boss:hs", "!go"));
        inputs.push(reaction("!r:hs"));
        inputs.push(reaction("!other:hs"));
        inputs.push(Input::Matrix(MatrixInput::Connected));
        inputs.push(Input::Matrix(MatrixInput::Disconnected));
        inputs
    }

    /// The JSON of each frame in `actions` for a plugin, with the connection.
    fn frames(actions: &[Action]) -> Vec<(u64, serde_json::Value)> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::ToPlugin(id, _) => {
                    let frame = response(action);
                    assert!(frame.is_object(), "a frame that is not a JSON object");
                    Some((*id, frame))
                }
                _ => None,
            })
            .collect()
    }

    /// The safety rules that must hold for one step from `before` with `input` to `after`.
    fn check_step(before: &RouterState, input: &Input, actions: &[Action], after: &RouterState) {
        let context = format!("{input:?} from {:?}", before.connections);
        // The state forgets a connection that the router asks to close.
        for action in actions {
            if let Action::CloseConnection(id) = action {
                assert!(!after.connections.contains_key(id), "{context}");
            }
        }
        // A connection has the flag `authed` exactly when it has a plugin id, and no two
        // connections have the same one.
        let mut ids = std::collections::BTreeSet::new();
        for conn in after.connections.values() {
            assert_eq!(conn.authed, conn.plugin_id.is_some(), "{context}");
            if let Some(plugin_id) = &conn.plugin_id {
                assert!(
                    !plugin_id.is_empty() && !plugin_id.contains('.'),
                    "{context}"
                );
                assert!(ids.insert(plugin_id.clone()), "{context}");
            }
        }
        // A frame goes only to a connection with the flag `authed`.
        for (id, _) in frames(actions) {
            assert!(is_authed(after, id), "{context}");
        }
        // A property key is in the namespace of the plugin of the connection.
        for action in actions {
            if let Action::Property { conn, op, .. } = action {
                let plugin_id = before
                    .connections
                    .get(conn)
                    .and_then(|conn| conn.plugin_id.clone())
                    .unwrap_or_default();
                let key = match op {
                    PropertyOp::Get { key }
                    | PropertyOp::Delete { key }
                    | PropertyOp::Set { key, .. } => key,
                    PropertyOp::Keys { prefix } => prefix,
                };
                assert!(valid_plugin_id(plugin_id.as_bytes()), "{context}");
                assert!(
                    in_namespace(key.as_bytes(), plugin_id.as_bytes()),
                    "{context}"
                );
            }
        }
        // A request of a connection that is not authenticated has no effect outside that
        // connection.
        if let Input::PluginRequest(id, _) = input {
            if !is_authed(before, *id) {
                for action in actions {
                    assert!(
                        matches!(action, Action::ToPlugin(to, _) | Action::CloseConnection(to) if to == id),
                        "{context}"
                    );
                }
            }
            // A request changes no other connection, authenticated or not.
            for (other, conn) in &before.connections {
                if other != id {
                    let kept = after.connections.get(other).map(|c| format!("{c:?}"));
                    assert_eq!(kept, Some(format!("{conn:?}")), "{context}");
                }
            }
        }
        // The plugin id of an authenticated connection never changes.
        for (id, conn) in &before.connections {
            if let (Some(old), Some(now)) = (&conn.plugin_id, after.connections.get(id)) {
                if *input != Input::PluginConnected(*id) {
                    assert_eq!(now.plugin_id.as_ref(), Some(old), "{context}");
                }
            }
        }
        // `decide` changes only the connections. The walk relies on it: it tells states apart
        // by their connections.
        assert_eq!(before.plugin_token, after.plugin_token, "{context}");
        assert_eq!(before.command_prefix, after.command_prefix, "{context}");
        assert_eq!(before.admins, after.admins, "{context}");
        assert_eq!(before.rooms, after.rooms, "{context}");
        assert_eq!(before.config, after.config, "{context}");
        // No action names a room outside the list of rooms.
        for action in actions {
            let room = match action {
                Action::Matrix(
                    MatrixAction::Message { room, .. }
                    | MatrixAction::MessageFormatted { room, .. }
                    | MatrixAction::Reply { room, .. }
                    | MatrixAction::React { room, .. }
                    | MatrixAction::Redact { room, .. },
                ) => Some(room),
                Action::Send { action, .. } => Some(&room_of(action).to_owned()),
                Action::MembersQuery { room, .. } => Some(room),
                _ => None,
            };
            assert!(
                room.is_none_or(|room| after.rooms.contains(room)),
                "{context}"
            );
        }
        // An event of a room outside the list gives no action.
        if let Input::Matrix(
            MatrixInput::Message { room, .. }
            | MatrixInput::Reaction { room, .. }
            | MatrixInput::Redaction { room, .. },
        ) = input
        {
            if !before.rooms.contains(room) {
                assert!(actions.is_empty(), "{context}");
            }
        }
        // Only a `hello` with the right token authenticates a connection.
        for (id, conn) in &after.connections {
            if conn.authed && !is_authed(before, *id) {
                let right = matches!(input, Input::PluginRequest(from, request)
                    if from == id
                        && request.action == "hello"
                        && request.params.first() == Some(&json!("secret")));
                assert!(right, "{context}");
            }
        }
        // The command is `admin_only`: it reaches no plugin when the sender is not an admin.
        if let Input::Matrix(MatrixInput::Message { sender, .. }) = input {
            if sender != "@boss:hs" {
                for (_, frame) in frames(actions) {
                    assert_ne!(frame["event"], json!("COMMAND"), "{context}");
                }
            }
        }
    }

    #[test]
    fn the_safety_rules_hold_in_every_reachable_state() {
        let mut start = state_with_token("secret");
        start.admins.insert("@boss:hs".into());
        let inputs = alphabet();

        // A walk over each state that any list of these inputs can reach from the start state.
        // `decide` changes only the connections, and `check_step` checks that. So two states
        // with the same connections behave the same. The number of such states is finite, so
        // the walk ends.
        let mut seen = std::collections::BTreeSet::new();
        let mut todo = vec![start];
        let mut commands_sent = 0;
        while let Some(state) = todo.pop() {
            if !seen.insert(format!("{:?}", state.connections)) {
                continue;
            }
            for input in &inputs {
                let mut after = state.clone();
                let actions = decide(&mut after, input.clone());
                check_step(&state, input, &actions, &after);
                commands_sent += frames(&actions)
                    .iter()
                    .filter(|(_, frame)| frame["event"] == json!("COMMAND"))
                    .count();
                todo.push(after);
            }
        }

        // The walk is not empty by mistake: it found the states that the rules are about.
        let both = seen.iter().any(|state| {
            state.contains(r#"plugin_id: Some("a")"#) && state.contains(r#"plugin_id: Some("b")"#)
        });
        assert!(both, "no state has both plugins");
        assert!(commands_sent > 0, "no command reached a plugin");
        // A connection is absent, not authenticated, or authenticated as `a` or `b` with or
        // without a subscription and a command: 10 cases. Three connections, with each plugin
        // id at most once: 8 states with no plugin, 96 with one and 192 with both.
        assert_eq!(seen.len(), 296);
    }
}
