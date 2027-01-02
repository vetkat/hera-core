//! The plugin SDK `hera-rs` against the real socket server and the real runtime loop.
//!
//! The streams are in memory, and the homeserver and the property store are the fakes. So
//! these tests check that the SDK and the core agree on the protocol. That is the names of the
//! requests, the order of the parameters, and the fields of the responses and the events.
//!
//! The module is inside the crate because `SocketServer::accept_loop`, which serves a
//! connection from memory, is visible only here.

use crate::action::MatrixAction;
use crate::input::{Input, MatrixInput};
use crate::runtime::{run, Effects};
use crate::socket::SocketServer;
use crate::state::RouterState;
use crate::store::MemStore;
use crate::traits::FakeMatrix;
use hera_rs::{CommandOptions, Error, Hello, Plugin, PluginEvent};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, Mutex};

const TOKEN: &str = "the-token-of-the-sdk-tests-0123456789";
const ROOM: &str = "!r:hs";
const ADMIN: &str = "@admin:hs";
const USER: &str = "@u:hs";

/// A running core: the socket server and the runtime loop, with the fakes.
struct Core {
    inputs: mpsc::Sender<Input>,
    matrix: Arc<FakeMatrix>,
    connections: mpsc::UnboundedSender<DuplexStream>,
}

fn start() -> Core {
    let (inputs, inbound) = mpsc::channel(1024);
    let server = SocketServer::new(inputs.clone());
    let matrix = Arc::new(FakeMatrix::default());
    matrix.set_members(ROOM, &["@b:hs", "@a:hs"]);
    let effects = Effects {
        socket: Arc::new(server.writers()),
        matrix: matrix.clone(),
        store: Arc::new(MemStore::default()),
    };
    let state = RouterState {
        plugin_token: TOKEN.into(),
        command_prefix: "!".into(),
        admins: [ADMIN.to_owned()].into(),
        rooms: [ROOM.to_owned()].into(),
        config: [("greeting".to_owned(), "hi".to_owned())].into(),
        ..RouterState::default()
    };
    tokio::spawn(run(state, inbound, effects));

    // The accept source gives each stream that a test sends, and then waits.
    let (connections, streams) = mpsc::unbounded_channel::<DuplexStream>();
    let streams = Arc::new(Mutex::new(streams));
    tokio::spawn(server.accept_loop(move || {
        let streams = Arc::clone(&streams);
        async move {
            match streams.lock().await.recv().await {
                Some(stream) => Ok(stream),
                None => std::future::pending().await,
            }
        }
    }));
    Core {
        inputs,
        matrix,
        connections,
    }
}

impl Core {
    /// A new connection, and the hello of a plugin on it.
    async fn hello(&self, token: &str, plugin_id: &str) -> Result<Plugin<DuplexStream>, Error> {
        let (plugin_side, core_side) = tokio::io::duplex(64 * 1024);
        self.connections.send(core_side).unwrap();
        within(Plugin::handshake(
            plugin_side,
            &Hello::new(token, plugin_id, "1.0"),
        ))
        .await
    }

    /// A client with a good hello.
    async fn plugin(&self, plugin_id: &str) -> Plugin<DuplexStream> {
        self.hello(TOKEN, plugin_id).await.unwrap()
    }

    async fn matrix_input(&self, input: MatrixInput) {
        self.inputs.send(Input::Matrix(input)).await.unwrap();
    }

    async fn message(&self, sender: &str, body: &str, event_id: &str) {
        self.matrix_input(MatrixInput::Message {
            room: ROOM.into(),
            sender: sender.into(),
            body: body.into(),
            event_id: event_id.into(),
            formatted_html: None,
            thread_root: None,
        })
        .await;
    }
}

async fn within<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("the test waited for something that did not happen")
}

#[tokio::test(start_paused = true)]
async fn a_plugin_answers_a_command() {
    let core = start();
    let mut plugin = core.plugin("ping").await;
    within(plugin.register_command("ping", &CommandOptions::default()))
        .await
        .unwrap();

    core.message(USER, "!ping a b", "$cmd").await;
    let event = within(plugin.next_event()).await.unwrap();
    assert_eq!(
        event,
        PluginEvent::Command {
            keyword: "ping".into(),
            room: ROOM.into(),
            sender: USER.into(),
            args: vec!["a".into(), "b".into()],
            event_id: "$cmd".into(),
            sender_is_admin: false,
        }
    );
    within(plugin.reply(ROOM, "$cmd", "pong")).await.unwrap();

    // `reply` returns when the send is in the queue. One worker does the sends and the
    // `members` queries in order. So the worker sent the reply before the answer to `members`.
    within(plugin.members(ROOM)).await.unwrap();
    assert_eq!(
        core.matrix.sent(),
        [MatrixAction::Reply {
            room: ROOM.into(),
            in_reply_to: "$cmd".into(),
            body: "pong".into(),
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn events_that_the_core_sends_before_a_response_arrive_in_order() {
    let core = start();
    let mut plugin = core.plugin("count").await;
    within(plugin.subscribe(&["MESSAGE"])).await.unwrap();

    // The two messages are in the input queue of the runtime before the request of the
    // plugin, so their events are on the connection before the response.
    core.message(ADMIN, "one", "$1").await;
    core.message(USER, "two", "$2").await;
    assert_eq!(within(plugin.property_get("count")).await.unwrap(), None);

    for (sender, body, event_id, admin) in [(ADMIN, "one", "$1", true), (USER, "two", "$2", false)]
    {
        assert_eq!(
            within(plugin.next_event()).await.unwrap(),
            PluginEvent::Message {
                room: ROOM.into(),
                sender: sender.into(),
                body: body.into(),
                event_id: event_id.into(),
                sender_is_admin: admin,
                formatted_html: None,
                thread_root: None,
            }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_core_refuses_a_wrong_token_a_wrong_id_and_an_id_that_is_in_use() {
    let core = start();
    assert!(matches!(
        core.hello("a-wrong-token-0123456789-0123456789", "ping")
            .await,
        Err(Error::Refused)
    ));
    assert!(matches!(
        core.hello(TOKEN, "a.b").await,
        Err(Error::Refused)
    ));
    assert!(matches!(core.hello(TOKEN, "").await, Err(Error::Refused)));

    let first = core.plugin("ping").await;
    assert!(matches!(
        core.hello(TOKEN, "ping").await,
        Err(Error::Refused)
    ));

    // The rule under `Connector::reconnect`: the id is free after the test drops the old client.
    // The core frees it when its loop handled the end of the old connection, so the test
    // tries until then.
    drop(first);
    let mut second = None;
    for _ in 0..100 {
        match core.hello(TOKEN, "ping").await {
            Ok(plugin) => {
                second = Some(plugin);
                break;
            }
            Err(Error::Refused) => tokio::time::sleep(Duration::from_millis(10)).await,
            Err(other) => panic!("{other}"),
        }
    }
    let mut second = second.expect("the plugin id did not get free");
    assert_eq!(within(second.rooms()).await.unwrap(), [ROOM]);
}

#[tokio::test(start_paused = true)]
async fn each_request_of_the_sdk_works_against_the_router() {
    let core = start();
    let mut plugin = core.plugin("all").await;

    within(plugin.subscribe(&["MESSAGE", "REACTION"]))
        .await
        .unwrap();
    within(plugin.unsubscribe(&["MESSAGE"])).await.unwrap();
    core.message(USER, "not for the plugin", "$0").await;

    within(plugin.message(ROOM, "plain")).await.unwrap();
    within(plugin.message_formatted(ROOM, "plain", "<b>html</b>"))
        .await
        .unwrap();
    within(plugin.reply(ROOM, "$e", "answer")).await.unwrap();
    within(plugin.react(ROOM, "$e", "+1")).await.unwrap();
    within(plugin.redact(ROOM, "$e", Some("spam")))
        .await
        .unwrap();
    within(plugin.redact(ROOM, "$f", None)).await.unwrap();

    assert_eq!(within(plugin.rooms()).await.unwrap(), [ROOM]);
    assert!(within(plugin.is_admin(ADMIN)).await.unwrap());
    assert!(!within(plugin.is_admin(USER)).await.unwrap());
    assert_eq!(
        within(plugin.members(ROOM)).await.unwrap(),
        ["@a:hs", "@b:hs"]
    );
    assert_eq!(within(plugin.config("greeting")).await.unwrap(), "hi");

    within(plugin.property_set("a.one", "1")).await.unwrap();
    within(plugin.property_set("a.two", "2")).await.unwrap();
    within(plugin.property_set("b", "3")).await.unwrap();
    assert_eq!(
        within(plugin.property_get("a.one"))
            .await
            .unwrap()
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        within(plugin.property_keys("a.")).await.unwrap(),
        ["a.one", "a.two"]
    );
    within(plugin.property_delete("a.one")).await.unwrap();
    assert_eq!(within(plugin.property_get("a.one")).await.unwrap(), None);

    // The answer to `members` came after the six sends, so they are all sent.
    assert_eq!(
        core.matrix.sent(),
        [
            MatrixAction::Message {
                room: ROOM.into(),
                body: "plain".into()
            },
            MatrixAction::MessageFormatted {
                room: ROOM.into(),
                plain: "plain".into(),
                html: "<b>html</b>".into()
            },
            MatrixAction::Reply {
                room: ROOM.into(),
                in_reply_to: "$e".into(),
                body: "answer".into()
            },
            MatrixAction::React {
                room: ROOM.into(),
                target: "$e".into(),
                emoji: "+1".into()
            },
            MatrixAction::Redact {
                room: ROOM.into(),
                target: "$e".into(),
                reason: Some("spam".into())
            },
            MatrixAction::Redact {
                room: ROOM.into(),
                target: "$f".into(),
                reason: None
            },
        ]
    );

    // The subscription to MESSAGE ended, so the first event is the reaction.
    core.matrix_input(MatrixInput::Reaction {
        room: ROOM.into(),
        sender: ADMIN.into(),
        target_event_id: "$e".into(),
        emoji: "+1".into(),
    })
    .await;
    assert_eq!(
        within(plugin.next_event()).await.unwrap(),
        PluginEvent::Reaction {
            room: ROOM.into(),
            sender: ADMIN.into(),
            target_event_id: "$e".into(),
            emoji: "+1".into(),
            sender_is_admin: true,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn the_other_events_of_the_router_have_the_fields_of_the_sdk() {
    let core = start();
    let mut plugin = core.plugin("events").await;
    within(plugin.subscribe(&["REDACTION"])).await.unwrap();

    core.matrix_input(MatrixInput::Redaction {
        room: ROOM.into(),
        sender: USER.into(),
        redacted_event_id: "$gone".into(),
    })
    .await;
    core.matrix_input(MatrixInput::Disconnected).await;
    core.matrix_input(MatrixInput::Connected).await;

    assert_eq!(
        within(plugin.next_event()).await.unwrap(),
        PluginEvent::Redaction {
            room: ROOM.into(),
            sender: USER.into(),
            redacted_event_id: "$gone".into(),
        }
    );
    assert_eq!(
        within(plugin.next_event()).await.unwrap(),
        PluginEvent::Disconnect
    );
    assert_eq!(
        within(plugin.next_event()).await.unwrap(),
        PluginEvent::Connect
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_of_the_router_leaves_the_client_usable() {
    let core = start();
    let mut plugin = core.plugin("fail").await;

    let error = within(plugin.config("absent")).await.unwrap_err();
    assert!(matches!(&error, Error::Failed { action, .. } if action == "config"));
    assert!(!error.is_fatal());

    let error = within(plugin.message("!other:hs", "hi")).await.unwrap_err();
    assert!(matches!(error, Error::Failed { .. }));

    let response = within(plugin.request("a_request_of_tomorrow", vec![]))
        .await
        .unwrap();
    assert!(!response.success);
    assert_eq!(response.error.as_deref(), Some("unknown request"));

    assert_eq!(within(plugin.rooms()).await.unwrap(), [ROOM]);
}
