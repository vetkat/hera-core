use crate::action::{Action, MatrixAction, PropertyOp};
use crate::input::Input;
use crate::router::{decide, reply, valid_plugin_id};
use crate::state::{ConnId, RouterState};
use crate::traits::{MatrixTransport, PluginSocket, PropertyStore};
use hera_proto::message::Response;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::mpsc;

/// The most sends and member queries that wait for the Matrix worker.
const MATRIX_QUEUE: usize = 64;
/// The most characters of a plugin id that the log shows.
const MAX_LOGGED_ID: usize = 64;
/// The most characters of an error text that the log shows.
const MAX_LOGGED_ERROR: usize = 200;
/// What the log shows for a plugin id that it must not print.
const INVALID_ID: &str = "<invalid>";

/// The outside of the runtime: the three effect traits.
#[derive(Clone)]
pub struct Effects {
    /// The connections to plugins.
    pub socket: Arc<dyn PluginSocket>,
    /// The Matrix rooms.
    pub matrix: Arc<dyn MatrixTransport>,
    /// The property store.
    pub store: Arc<dyn PropertyStore>,
}

/// One piece of work for the Matrix worker.
enum Job {
    /// Send this to a room.
    Send(MatrixAction),
    /// Look up the members of `room` and send the response to connection `conn`.
    Members {
        conn: ConnId,
        did: String,
        room: String,
    },
}

/// What the store gave for one operation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StoreResult {
    /// The store did a `set` or a `delete`.
    Done,
    /// The value of a `get`, or `None` when the key does not exist.
    Value(Option<String>),
    /// The full keys of a `keys`.
    Keys(Vec<String>),
    /// The store returned an error.
    Failed,
}

/// Why a `members` request has no list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MembersFailure {
    /// The Matrix queue is full.
    Busy,
    /// The transport returned an error.
    Failed,
}

/// The response to a `property` request of the plugin `plugin_id`.
///
/// The store holds full keys, `<plugin_id>.<key>`. A `keys` response gives each key with that
/// prefix removed, and leaves out a key that does not have it.
fn property_response(did: &str, result: StoreResult, plugin_id: &str) -> Response {
    match result {
        StoreResult::Done => Response::ok(did),
        StoreResult::Value(value) => {
            Response::ok(did).with("value", value.map_or(Value::Null, Value::String))
        }
        StoreResult::Keys(full_keys) => {
            let mut prefix = String::with_capacity(plugin_id.len() + 1);
            prefix.push_str(plugin_id);
            prefix.push('.');
            let keys = full_keys
                .iter()
                .filter_map(|key| key.strip_prefix(prefix.as_str()))
                .map(|key| Value::String(key.to_owned()))
                .collect();
            Response::ok(did).with("keys", Value::Array(keys))
        }
        StoreResult::Failed => Response::fail(did, "store error"),
    }
}

/// The response to a `members` request for `room`. It names the room, so that a plugin can
/// pair it with its request. The members are in the order of their bytes.
fn members_response(
    did: &str,
    room: &str,
    result: Result<Vec<String>, MembersFailure>,
) -> Response {
    let response = match result {
        Ok(mut members) => {
            members.sort_unstable();
            let members = members.into_iter().map(Value::String).collect();
            Response::ok(did).with("members", Value::Array(members))
        }
        Err(MembersFailure::Busy) => Response::fail(did, "busy"),
        Err(MembersFailure::Failed) => Response::fail(did, "members failed"),
    };
    response.with("room", Value::String(room.to_owned()))
}

/// For a `hello` request: its connection, and the plugin id as the log can show it.
///
/// The id is text of a peer that did not prove the token yet. The log shows it only when it is
/// a valid plugin id of at most 64 characters and is not the token. A plugin that gives its
/// parameters in the wrong order must not find its token in the log. In each other case the
/// text is `<invalid>`.
fn hello_plugin_id(input: &Input, token: &str) -> Option<(ConnId, String)> {
    let Input::PluginRequest(conn, request) = input else {
        return None;
    };
    if request.action != "hello" {
        return None;
    }
    let shown = request
        .params
        .get(1)
        .and_then(Value::as_str)
        .filter(|id| {
            valid_plugin_id(id.as_bytes()) && id.chars().count() <= MAX_LOGGED_ID && *id != token
        })
        .unwrap_or(INVALID_ID);
    Some((*conn, shown.to_owned()))
}

/// The start of the text of `error`, for a log line. The log prints it in quotes, with control
/// characters escaped.
///
/// An error of the transport can repeat text that a plugin chose, such as an event id that is
/// not valid. So the log line has a limit, and a line end in the text cannot start a new line.
fn short_error(error: &anyhow::Error) -> String {
    error.to_string().chars().take(MAX_LOGGED_ERROR).collect()
}

/// The name of the kind of a Matrix action and its room, for a log line. A log line never
/// shows an action: it holds the text of a message.
fn kind_and_room(action: &MatrixAction) -> (&'static str, &str) {
    match action {
        MatrixAction::Message { room, .. } => ("message", room),
        MatrixAction::MessageFormatted { room, .. } => ("message_formatted", room),
        MatrixAction::Reply { room, .. } => ("reply", room),
        MatrixAction::React { room, .. } => ("react", room),
        MatrixAction::Redact { room, .. } => ("redact", room),
    }
}

/// Performs an action that needs only the socket. [`reply`] gives only such actions.
fn perform_on_socket(socket: &dyn PluginSocket, action: Action) {
    match action {
        Action::ToPlugin(conn, frame) => socket.send(conn, frame),
        Action::CloseConnection(conn) => socket.close(conn),
        Action::Matrix(_)
        | Action::Send { .. }
        | Action::Property { .. }
        | Action::MembersQuery { .. } => {}
    }
}

/// Runs one operation on the store. This function logs an error of the store.
async fn run_on_store(store: &dyn PropertyStore, conn: ConnId, op: PropertyOp) -> StoreResult {
    let result = match op {
        PropertyOp::Get { key } => store.get(&key).await.map(StoreResult::Value),
        PropertyOp::Set { key, value } => store.set(&key, &value).await.map(|()| StoreResult::Done),
        PropertyOp::Delete { key } => store.delete(&key).await.map(|()| StoreResult::Done),
        PropertyOp::Keys { prefix } => store.keys(&prefix).await.map(StoreResult::Keys),
    };
    result.unwrap_or_else(|error| {
        tracing::warn!(conn, error = ?short_error(&error), "the property store returned an error");
        StoreResult::Failed
    })
}

/// Handles one input: asks the router, then performs each action in order.
async fn step(state: &mut RouterState, input: Input, effects: &Effects, queue: &mpsc::Sender<Job>) {
    let hello = hello_plugin_id(&input, &state.plugin_token);
    let actions = decide(state, input);
    if let Some((conn, plugin_id)) = hello {
        if actions.contains(&Action::CloseConnection(conn)) {
            tracing::warn!(conn, plugin_id = ?plugin_id, "a hello was refused; closing the connection");
        }
    }
    for action in actions {
        match action {
            Action::ToPlugin(..) | Action::CloseConnection(_) => {
                perform_on_socket(effects.socket.as_ref(), action);
            }
            Action::Property { conn, did, op } => {
                let plugin_id = state
                    .connections
                    .get(&conn)
                    .and_then(|connection| connection.plugin_id.clone());
                // The router gives this action only for a connection with a plugin id.
                let Some(plugin_id) = plugin_id else {
                    continue;
                };
                let result = run_on_store(effects.store.as_ref(), conn, op).await;
                let response = property_response(&did, result, &plugin_id);
                perform_on_socket(effects.socket.as_ref(), reply(conn, response));
            }
            Action::Matrix(action) => {
                let (kind, room) = kind_and_room(&action);
                let room = room.to_owned();
                if queue.try_send(Job::Send(action)).is_err() {
                    tracing::warn!(
                        kind,
                        room,
                        "the Matrix queue is full; the action is dropped"
                    );
                }
            }
            Action::Send { conn, did, action } => {
                // `ok` means that the action is in the queue, and not that it reached the room.
                let response = match queue.try_send(Job::Send(action)) {
                    Ok(()) => Response::ok(&did),
                    Err(_) => Response::fail(&did, "busy"),
                };
                perform_on_socket(effects.socket.as_ref(), reply(conn, response));
            }
            Action::MembersQuery { conn, did, room } => {
                let job = Job::Members { conn, did, room };
                if let Err(refused) = queue.try_send(job) {
                    let (mpsc::error::TrySendError::Full(job)
                    | mpsc::error::TrySendError::Closed(job)) = refused;
                    if let Job::Members { conn, did, room } = job {
                        let response = members_response(&did, &room, Err(MembersFailure::Busy));
                        perform_on_socket(effects.socket.as_ref(), reply(conn, response));
                    }
                }
            }
        }
    }
}

/// The Matrix worker: performs the jobs one at a time, in the order of the queue, until the
/// loop closed the queue and the queue is empty.
async fn matrix_worker(
    mut jobs: mpsc::Receiver<Job>,
    matrix: Arc<dyn MatrixTransport>,
    socket: Arc<dyn PluginSocket>,
) {
    while let Some(job) = jobs.recv().await {
        match job {
            Job::Send(action) => {
                let (kind, room) = kind_and_room(&action);
                let room = room.to_owned();
                if let Err(error) = matrix.send(action).await {
                    tracing::warn!(kind, room, error = ?short_error(&error), "a Matrix action failed");
                }
            }
            Job::Members { conn, did, room } => {
                let result = matrix.members(&room).await.map_err(|error| {
                    tracing::warn!(conn, room, error = ?short_error(&error), "a members query failed");
                    MembersFailure::Failed
                });
                let response = members_response(&did, &room, result);
                perform_on_socket(socket.as_ref(), reply(conn, response));
            }
        }
    }
}

/// The loop of the bot. It owns the state of the router.
///
/// For each input it calls [`decide`] and performs the actions in their order. It waits for
/// the property store, and never for Matrix: sends and member queries go into a queue of 64
/// entries, and one worker performs them in order. When that queue is full, a send of a plugin
/// and a `members` request get the failure response `busy`.
///
/// The worker is part of this future, and the function starts no task. The function returns
/// when the senders closed `inbound` and the worker performed what was in the queue.
pub async fn run(mut state: RouterState, mut inbound: mpsc::Receiver<Input>, effects: Effects) {
    let (queue, jobs) = mpsc::channel(MATRIX_QUEUE);
    let worker = matrix_worker(jobs, effects.matrix.clone(), effects.socket.clone());
    let inputs = async move {
        while let Some(input) = inbound.recv().await {
            step(&mut state, input, &effects, &queue).await;
            // The tasks of the socket write the frames. Give them a turn.
            tokio::task::yield_now().await;
        }
        // `queue` ends here, which tells the worker to finish.
    };
    tokio::join!(inputs, worker);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::input::MatrixInput;
    use crate::socket::SocketServer;
    use crate::store::{locked, MemStore};
    use crate::traits::FakeMatrix;
    use async_trait::async_trait;
    use hera_proto::frame::decode_frame;
    use hera_proto::message::Request;
    use serde_json::json;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Semaphore;
    use tokio::task::JoinHandle;

    const TOKEN: &str = "secret";
    const ROOM: &str = "!r:hs";

    /// What a plugin connection got.
    #[derive(Debug, PartialEq)]
    enum Out {
        Frame(ConnId, Value),
        Close(ConnId),
    }

    /// A [`PluginSocket`] that gives each frame and each close to the test.
    struct FakeSocket(mpsc::UnboundedSender<Out>);

    impl PluginSocket for FakeSocket {
        fn send(&self, conn: ConnId, frame: Vec<u8>) {
            let (json, _) = decode_frame(&frame).unwrap().unwrap();
            let _ = self
                .0
                .send(Out::Frame(conn, serde_json::from_str(&json).unwrap()));
        }

        fn close(&self, conn: ConnId) {
            let _ = self.0.send(Out::Close(conn));
        }
    }

    /// A [`MatrixTransport`] whose calls wait until the test opens the gate. It uses no clock.
    #[derive(Default)]
    struct GatedMatrix {
        gate: Option<Semaphore>,
        inner: FakeMatrix,
    }

    impl GatedMatrix {
        fn shut() -> Self {
            Self {
                gate: Some(Semaphore::new(0)),
                inner: FakeMatrix::default(),
            }
        }

        fn open(&self) {
            if let Some(gate) = &self.gate {
                gate.add_permits(Semaphore::MAX_PERMITS / 2);
            }
        }

        async fn pass(&self) {
            if let Some(gate) = &self.gate {
                gate.acquire().await.unwrap().forget();
            }
        }
    }

    #[async_trait]
    impl MatrixTransport for GatedMatrix {
        async fn send(&self, action: MatrixAction) -> anyhow::Result<()> {
            self.pass().await;
            self.inner.send(action).await
        }

        async fn members(&self, room: &str) -> anyhow::Result<Vec<String>> {
            self.pass().await;
            self.inner.members(room).await
        }
    }

    /// A [`PropertyStore`] that fails each call.
    struct BrokenStore;

    #[async_trait]
    impl PropertyStore for BrokenStore {
        async fn get(&self, _: &str) -> anyhow::Result<Option<String>> {
            anyhow::bail!("broken")
        }
        async fn set(&self, _: &str, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("broken")
        }
        async fn delete(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("broken")
        }
        async fn keys(&self, _: &str) -> anyhow::Result<Vec<String>> {
            anyhow::bail!("broken")
        }
    }

    /// Waits for `future`, and fails the test when it does not finish. The tests pause the
    /// clock: it jumps ahead when each task waits, so a test that hangs fails at once.
    async fn within<F: std::future::Future>(future: F) -> F::Output {
        tokio::time::timeout(std::time::Duration::from_secs(5), future)
            .await
            .expect("the loop gave no result")
    }

    /// A running loop with its fakes.
    struct Bench {
        inputs: mpsc::Sender<Input>,
        out: mpsc::UnboundedReceiver<Out>,
        matrix: Arc<GatedMatrix>,
        store: Arc<MemStore>,
        running: JoinHandle<()>,
    }

    fn start_with(matrix: GatedMatrix, broken_store: bool) -> Bench {
        let (inputs, inbound) = mpsc::channel(1024);
        let (frames, out) = mpsc::unbounded_channel();
        let matrix = Arc::new(matrix);
        let store = Arc::new(MemStore::default());
        let effects = Effects {
            socket: Arc::new(FakeSocket(frames)),
            matrix: matrix.clone(),
            store: if broken_store {
                Arc::new(BrokenStore)
            } else {
                store.clone()
            },
        };
        let state = RouterState {
            plugin_token: TOKEN.into(),
            command_prefix: "!".into(),
            rooms: [ROOM.to_owned()].into(),
            ..RouterState::default()
        };
        let running = tokio::spawn(run(state, inbound, effects));
        Bench {
            inputs,
            out,
            matrix,
            store,
            running,
        }
    }

    fn start() -> Bench {
        start_with(GatedMatrix::default(), false)
    }

    impl Bench {
        async fn give(&self, input: Input) {
            self.inputs.send(input).await.unwrap();
        }

        /// Sends a request of connection `conn`. It does not wait for a response.
        async fn ask(&self, conn: ConnId, action: &str, params: Vec<Value>) {
            let request = Request {
                action: action.into(),
                params,
            };
            self.give(Input::PluginRequest(conn, request)).await;
        }

        /// The next thing that a plugin connection got.
        async fn next(&mut self) -> Out {
            within(self.out.recv()).await.unwrap()
        }

        /// Sends a request and gives the next frame, which must be for `conn`.
        async fn call(&mut self, conn: ConnId, action: &str, params: Vec<Value>) -> Value {
            self.ask(conn, action, params).await;
            match self.next().await {
                Out::Frame(to, frame) if to == conn => frame,
                other => panic!("expected a frame for {conn}, got {other:?}"),
            }
        }

        /// Connects `conn` as the plugin `plugin_id`.
        async fn join(&mut self, conn: ConnId, plugin_id: &str) {
            self.give(Input::PluginConnected(conn)).await;
            let response = self
                .call(conn, "hello", vec![json!(TOKEN), json!(plugin_id)])
                .await;
            assert_eq!(response, json!({"did": "hello", "success": true}));
        }

        /// Closes the input channel and waits for the loop to return. Gives what is left.
        async fn finish(mut self) -> (Arc<GatedMatrix>, Vec<Out>) {
            drop(self.inputs);
            within(self.running).await.unwrap();
            let mut rest = Vec::new();
            while let Ok(out) = self.out.try_recv() {
                rest.push(out);
            }
            (self.matrix, rest)
        }
    }

    fn message(body: &str) -> Input {
        Input::Matrix(MatrixInput::Message {
            room: ROOM.into(),
            sender: "@u:hs".into(),
            body: body.into(),
            event_id: "$e".into(),
            formatted_html: None,
            thread_root: None,
        })
    }

    fn sent(body: &str) -> MatrixAction {
        MatrixAction::Message {
            room: ROOM.into(),
            body: body.into(),
        }
    }

    // ---- the pure functions ----

    #[test]
    fn property_responses_have_their_fields() {
        let json =
            |result| serde_json::to_value(property_response("property", result, "ping")).unwrap();
        assert_eq!(
            json(StoreResult::Value(Some("1".into()))),
            json!({"did": "property", "success": true, "value": "1"})
        );
        assert_eq!(
            json(StoreResult::Value(None)),
            json!({"did": "property", "success": true, "value": null})
        );
        assert_eq!(
            json(StoreResult::Done),
            json!({"did": "property", "success": true})
        );
        assert_eq!(
            json(StoreResult::Failed),
            json!({"did": "property", "success": false, "error": "store error"})
        );
    }

    #[test]
    fn a_keys_response_has_no_plugin_prefix_and_no_key_of_another_plugin() {
        let full = vec![
            "ping.count".to_owned(),
            "ping.a.b".to_owned(),
            "pingpong.x".to_owned(),
            "other.y".to_owned(),
        ];
        assert_eq!(
            serde_json::to_value(property_response(
                "property",
                StoreResult::Keys(full),
                "ping"
            ))
            .unwrap(),
            json!({"did": "property", "success": true, "keys": ["count", "a.b"]})
        );
    }

    #[test]
    fn members_responses_name_the_room() {
        let json =
            |result| serde_json::to_value(members_response("members", ROOM, result)).unwrap();
        assert_eq!(
            json(Ok(vec!["@b:hs".to_owned(), "@a:hs".to_owned()])),
            json!({"did": "members", "success": true, "room": ROOM, "members": ["@a:hs", "@b:hs"]})
        );
        assert_eq!(
            json(Err(MembersFailure::Busy)),
            json!({"did": "members", "success": false, "error": "busy", "room": ROOM})
        );
        assert_eq!(
            json(Err(MembersFailure::Failed)),
            json!({"did": "members", "success": false, "error": "members failed", "room": ROOM})
        );
    }

    #[test]
    fn an_error_text_in_the_log_is_short() {
        let long = anyhow::anyhow!("{}", "é".repeat(500));
        assert_eq!(short_error(&long), "é".repeat(200));
        assert_eq!(short_error(&anyhow::anyhow!("short")), "short");
    }

    #[test]
    fn the_plugin_id_of_a_hello_is_shown_only_when_it_is_safe() {
        let hello = |params: Vec<Value>| {
            Input::PluginRequest(
                7,
                Request {
                    action: "hello".into(),
                    params,
                },
            )
        };
        let shown = |params| hello_plugin_id(&hello(params), TOKEN).map(|(_, id)| id);
        assert_eq!(
            hello_plugin_id(&hello(vec![json!("wrong"), json!("ping")]), TOKEN),
            Some((7, "ping".to_owned()))
        );
        let invalid = Some(INVALID_ID.to_owned());
        assert_eq!(shown(vec![json!("wrong"), json!("a.b")]), invalid);
        assert_eq!(shown(vec![json!("wrong"), json!("")]), invalid);
        assert_eq!(shown(vec![json!("wrong"), json!(7)]), invalid);
        assert_eq!(shown(vec![json!("wrong")]), invalid);
        assert_eq!(shown(vec![json!("ping"), json!(TOKEN)]), invalid);
        assert_eq!(
            shown(vec![json!("t"), json!("é".repeat(64))]),
            Some("é".repeat(64))
        );
        assert_eq!(shown(vec![json!("t"), json!("a".repeat(65))]), invalid);

        let other = Input::PluginRequest(
            7,
            Request {
                action: "subscribe".into(),
                params: vec![json!("a"), json!("b")],
            },
        );
        assert_eq!(hello_plugin_id(&other, TOKEN), None);
        assert_eq!(hello_plugin_id(&Input::PluginConnected(7), TOKEN), None);
    }

    // ---- the loop ----

    #[tokio::test(start_paused = true)]
    async fn a_plugin_gets_a_message_and_uses_the_store() {
        let mut bench = start();
        bench.join(1, "ping").await;
        let subscribed = bench.call(1, "subscribe", vec![json!("MESSAGE")]).await;
        assert_eq!(subscribed["success"], json!(true));

        bench.give(message("hello")).await;
        let Out::Frame(1, event) = bench.next().await else {
            panic!("expected an event for connection 1");
        };
        assert_eq!(event["event"], json!("MESSAGE"));
        assert!(event["params"]
            .as_array()
            .unwrap()
            .contains(&json!("hello")));

        let set = bench
            .call(
                1,
                "property",
                vec![json!("set"), json!("count"), json!("1")],
            )
            .await;
        assert_eq!(set, json!({"did": "property", "success": true}));
        assert_eq!(
            bench.store.get("ping.count").await.unwrap(),
            Some("1".to_owned())
        );
        let get = bench
            .call(1, "property", vec![json!("get"), json!("count")])
            .await;
        assert_eq!(
            get,
            json!({"did": "property", "success": true, "value": "1"})
        );
        let keys = bench.call(1, "property", vec![json!("keys")]).await;
        assert_eq!(
            keys,
            json!({"did": "property", "success": true, "keys": ["count"]})
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_close_action_closes_the_socket() {
        let mut bench = start();
        bench.give(Input::PluginConnected(1)).await;
        bench
            .ask(1, "hello", vec![json!("wrong"), json!("ping")])
            .await;
        assert_eq!(bench.next().await, Out::Close(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_store_that_fails_gives_the_failure_response() {
        let mut bench = start_with(GatedMatrix::default(), true);
        bench.join(1, "ping").await;
        for params in [
            vec![json!("get"), json!("k")],
            vec![json!("set"), json!("k"), json!("v")],
            vec![json!("delete"), json!("k")],
            vec![json!("keys")],
        ] {
            assert_eq!(
                bench.call(1, "property", params).await,
                json!({"did": "property", "success": false, "error": "store error"})
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_response_that_is_too_large_gives_the_failure_response() {
        let mut bench = start();
        bench.join(1, "ping").await;
        // 2000 keys of more than 600 bytes are more than a frame of 1 MiB.
        for number in 0..2000 {
            let key = format!("ping.{number:04}{}", "k".repeat(600));
            bench.store.set(&key, "v").await.unwrap();
        }
        assert_eq!(
            bench.call(1, "property", vec![json!("keys")]).await,
            json!({"did": "property", "success": false, "error": "response too large"})
        );
        // The connection stays.
        let get = bench
            .call(1, "property", vec![json!("get"), json!("none")])
            .await;
        assert_eq!(get["success"], json!(true));
    }

    #[tokio::test(start_paused = true)]
    async fn run_returns_when_the_input_channel_closes() {
        let bench = start();
        let (_, rest) = bench.finish().await;
        assert!(rest.is_empty());
    }

    // ---- the Matrix worker ----

    #[tokio::test(start_paused = true)]
    async fn sends_keep_their_order() {
        let mut bench = start();
        bench.join(1, "ping").await;
        for body in ["one", "two", "three"] {
            let response = bench
                .call(1, "message", vec![json!(ROOM), json!(body)])
                .await;
            assert_eq!(response, json!({"did": "message", "success": true}));
        }
        let (matrix, _) = bench.finish().await;
        assert_eq!(
            matrix.inner.sent(),
            vec![sent("one"), sent("two"), sent("three")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_of_send_does_not_stop_the_worker() {
        let mut bench = start();
        bench.join(1, "ping").await;
        bench.matrix.inner.set_failing(true);
        bench
            .call(1, "message", vec![json!(ROOM), json!("lost")])
            .await;
        // A members query after the send shows that the worker did the send.
        let failed = bench.call(1, "members", vec![json!(ROOM)]).await;
        assert_eq!(
            failed,
            json!({"did": "members", "success": false, "error": "members failed", "room": ROOM})
        );
        bench.matrix.inner.set_failing(false);
        bench
            .call(1, "message", vec![json!(ROOM), json!("kept")])
            .await;
        let (matrix, _) = bench.finish().await;
        assert_eq!(matrix.inner.sent(), vec![sent("kept")]);
    }

    #[tokio::test(start_paused = true)]
    async fn members_gives_the_response_of_the_transport() {
        let mut bench = start();
        bench.join(1, "ping").await;
        bench.matrix.inner.set_members(ROOM, &["@b:hs", "@a:hs"]);
        assert_eq!(
            bench.call(1, "members", vec![json!(ROOM)]).await,
            json!({"did": "members", "success": true, "room": ROOM, "members": ["@a:hs", "@b:hs"]})
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_that_waits_does_not_stop_the_loop() {
        let mut bench = start_with(GatedMatrix::shut(), false);
        bench.join(1, "slow").await;
        bench.join(2, "other").await;
        bench
            .call(1, "message", vec![json!(ROOM), json!("waits")])
            .await;

        let get = bench
            .call(2, "property", vec![json!("get"), json!("k")])
            .await;
        assert_eq!(
            get,
            json!({"did": "property", "success": true, "value": null})
        );
        assert!(bench.matrix.inner.sent().is_empty());

        bench.matrix.open();
        let (matrix, _) = bench.finish().await;
        assert_eq!(matrix.inner.sent(), vec![sent("waits")]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_queue_answers_busy_to_a_send_and_to_members() {
        let mut bench = start_with(GatedMatrix::shut(), false);
        bench.join(1, "ping").await;
        assert_eq!(MATRIX_QUEUE, 64);
        // The worker holds the first send at the gate. The next 64 fill the queue.
        for number in 0..=MATRIX_QUEUE {
            let body = json!(number.to_string());
            bench.call(1, "message", vec![json!(ROOM), body]).await;
        }
        let refused = bench
            .call(1, "message", vec![json!(ROOM), json!("refused")])
            .await;
        assert_eq!(
            refused,
            json!({"did": "message", "success": false, "error": "busy"})
        );
        assert_eq!(
            bench.call(1, "members", vec![json!(ROOM)]).await,
            json!({"did": "members", "success": false, "error": "busy", "room": ROOM})
        );

        bench.matrix.open();
        let (matrix, _) = bench.finish().await;
        let bodies: Vec<MatrixAction> = (0..=MATRIX_QUEUE)
            .map(|number| sent(&number.to_string()))
            .collect();
        assert_eq!(matrix.inner.sent(), bodies);
    }

    #[tokio::test(start_paused = true)]
    async fn a_members_query_of_a_connection_that_ended_is_still_answered() {
        let mut bench = start_with(GatedMatrix::shut(), false);
        bench.join(1, "ping").await;
        bench.ask(1, "members", vec![json!(ROOM)]).await;
        bench.give(Input::PluginDisconnected(1)).await;
        // The plugin id is free again only after the loop took the disconnect.
        bench.join(2, "ping").await;
        bench.matrix.open();
        // The socket gets the response for connection 1. The real socket drops it: the
        // connection ended, and no connection gets its number again.
        let (_, rest) = bench.finish().await;
        assert_eq!(rest.len(), 1);
        assert!(matches!(&rest[0], Out::Frame(1, frame) if frame["did"] == json!("members")));
    }

    #[tokio::test(start_paused = true)]
    async fn the_worker_performs_what_is_left_when_the_channel_closes() {
        let mut bench = start_with(GatedMatrix::shut(), false);
        bench.join(1, "ping").await;
        for body in ["one", "two"] {
            bench
                .call(1, "message", vec![json!(ROOM), json!(body)])
                .await;
        }
        let matrix = bench.matrix.clone();
        let finished = tokio::spawn(bench.finish());
        // The loop ended its inputs and waits for the worker, which waits at the gate.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(!finished.is_finished());
        matrix.open();
        let (matrix, _) = finished.await.unwrap();
        assert_eq!(matrix.inner.sent(), vec![sent("one"), sent("two")]);
    }

    // ---- the loop with the real socket server ----

    /// Reads the next frame of a plugin connection.
    async fn read_frame(stream: &mut tokio::io::DuplexStream, buffer: &mut Vec<u8>) -> Value {
        loop {
            if let Some((json, used)) = decode_frame(buffer).unwrap() {
                buffer.drain(..used);
                return serde_json::from_str(&json).unwrap();
            }
            let mut chunk = [0_u8; 4096];
            let read = within(stream.read(&mut chunk)).await.unwrap();
            assert!(read > 0, "the core closed the connection");
            buffer.extend_from_slice(&chunk[..read]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_burst_of_500_messages_reaches_a_plugin_that_reads() {
        let (inputs, inbound) = mpsc::channel(1024);
        let server = SocketServer::new(inputs.clone());
        let effects = Effects {
            socket: Arc::new(server.writers()),
            matrix: Arc::new(FakeMatrix::default()),
            store: Arc::new(MemStore::default()),
        };
        let state = RouterState {
            plugin_token: TOKEN.into(),
            rooms: [ROOM.to_owned()].into(),
            ..RouterState::default()
        };
        tokio::spawn(run(state, inbound, effects));

        // The accept source gives one connection, and then waits for ever.
        let (mut plugin, core_side) = tokio::io::duplex(4096);
        let waiting = Mutex::new(Some(core_side));
        tokio::spawn(server.accept_loop(move || {
            let stream = locked(&waiting).take();
            async move {
                match stream {
                    Some(stream) => Ok(stream),
                    None => std::future::pending().await,
                }
            }
        }));

        let mut buffer = Vec::new();
        for request in [
            json!({"do": "hello", "params": [TOKEN, "ping"]}),
            json!({"do": "subscribe", "params": ["MESSAGE"]}),
        ] {
            let frame = hera_proto::frame::encode_frame(&request.to_string()).unwrap();
            plugin.write_all(&frame).await.unwrap();
            assert_eq!(
                read_frame(&mut plugin, &mut buffer).await["success"],
                json!(true)
            );
        }

        for number in 0..500 {
            inputs.send(message(&number.to_string())).await.unwrap();
        }
        for number in 0..500 {
            let event = read_frame(&mut plugin, &mut buffer).await;
            assert_eq!(event["event"], json!("MESSAGE"));
            let params = event["params"].as_array().unwrap();
            assert!(
                params.contains(&json!(number.to_string())),
                "{number}: {event}"
            );
        }
    }
}
