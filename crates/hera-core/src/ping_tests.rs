//! The full loop: a Matrix message goes through the router to the reference plugin
//! `hera-plugin-ping`, and the reply of the plugin goes to the homeserver.
//!
//! The socket server, the runtime loop, the SDK and the code of the plugin are the real ones.
//! The streams are in memory, and the homeserver and the property store are the fakes.
//!
//! The module is inside the crate because `SocketServer::accept_loop`, which serves a
//! connection from memory, is visible only here.

use crate::action::MatrixAction;
use crate::input::{Input, MatrixInput};
use crate::runtime::{run, Effects};
use crate::socket::{SocketServer, Writers};
use crate::state::RouterState;
use crate::store::MemStore;
use crate::traits::{FakeMatrix, PluginSocket};
use hera_rs::{Error, Hello, Plugin};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;

const TOKEN: &str = "the-token-of-the-ping-tests-012345678";
const ROOM: &str = "!r:hs";

/// A running core: the socket server and the runtime loop, with the fakes.
struct Core {
    inputs: mpsc::Sender<Input>,
    matrix: Arc<FakeMatrix>,
    connections: mpsc::UnboundedSender<DuplexStream>,
    writers: Writers,
}

fn start() -> Core {
    let (inputs, inbound) = mpsc::channel(1024);
    let server = SocketServer::new(inputs.clone());
    let writers = server.writers();
    let matrix = Arc::new(FakeMatrix::default());
    let effects = Effects {
        socket: Arc::new(server.writers()),
        matrix: matrix.clone(),
        store: Arc::new(MemStore::default()),
    };
    let state = RouterState {
        plugin_token: TOKEN.into(),
        command_prefix: "!".into(),
        rooms: [ROOM.to_owned()].into(),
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
        writers,
    }
}

/// Waits until no task can run. The clock of these tests moves only then, and no timer of the
/// core is shorter than 1 millisecond.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

impl Core {
    /// Starts the ping plugin on a new connection. Returns the task of `serve`, which ends
    /// with the error of `serve`.
    async fn ping_plugin(&self) -> JoinHandle<Error> {
        let (plugin_side, core_side) = tokio::io::duplex(64 * 1024);
        self.connections.send(core_side).unwrap();
        let hello = Hello::new(TOKEN, "ping", "1.0");
        let mut plugin = tokio::time::timeout(
            Duration::from_secs(5),
            Plugin::handshake(plugin_side, &hello),
        )
        .await
        .expect("the core did not answer the hello")
        .unwrap();
        let serving = tokio::spawn(async move {
            match hera_plugin_ping::serve(&mut plugin).await {
                Err(error) => error,
                Ok(never) => match never {},
            }
        });
        settle().await;
        serving
    }

    /// Gives a message to the loop, as the Matrix transport does, and waits for its effects.
    async fn message(&self, room: &str, body: &str, event_id: &str) {
        let input = MatrixInput::Message {
            room: room.into(),
            sender: "@u:hs".into(),
            body: body.into(),
            event_id: event_id.into(),
            formatted_html: None,
            thread_root: None,
        };
        self.inputs.send(Input::Matrix(input)).await.unwrap();
        settle().await;
    }
}

fn pong(event_id: &str) -> MatrixAction {
    MatrixAction::Reply {
        room: ROOM.into(),
        in_reply_to: event_id.into(),
        body: "pong".into(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_ping_in_a_room_gets_pong_as_a_reply() {
    let core = start();
    let serving = core.ping_plugin().await;

    core.message(ROOM, "!ping", "$e1").await;

    assert_eq!(core.matrix.sent(), vec![pong("$e1")]);
    assert!(!serving.is_finished());
}

#[tokio::test(start_paused = true)]
async fn another_command_gets_no_reply() {
    let core = start();
    let _serving = core.ping_plugin().await;

    core.message(ROOM, "!pong", "$e1").await;
    core.message(ROOM, "!ping", "$e2").await;

    // Exactly one send, so the first message gave none.
    assert_eq!(core.matrix.sent(), vec![pong("$e2")]);
}

#[tokio::test(start_paused = true)]
async fn the_plugin_answers_each_ping() {
    let core = start();
    let _serving = core.ping_plugin().await;

    core.message(ROOM, "!ping", "$e1").await;
    core.message(ROOM, "!ping with words", "$e2").await;

    assert_eq!(core.matrix.sent(), vec![pong("$e1"), pong("$e2")]);
}

#[tokio::test(start_paused = true)]
async fn a_new_connection_of_the_plugin_answers_again() {
    let core = start();
    let first = core.ping_plugin().await;
    core.message(ROOM, "!ping", "$e1").await;

    // The core ends the first connection, which has the number 1.
    core.writers.close(1);
    settle().await;
    assert!(first.is_finished());
    let error = first.await.unwrap();
    assert!(matches!(error, Error::Closed), "{error}");

    // No plugin has the command now.
    core.message(ROOM, "!ping", "$e2").await;
    assert_eq!(core.matrix.sent(), vec![pong("$e1")]);

    let _second = core.ping_plugin().await;
    core.message(ROOM, "!ping", "$e3").await;
    assert_eq!(core.matrix.sent(), vec![pong("$e1"), pong("$e3")]);
}
