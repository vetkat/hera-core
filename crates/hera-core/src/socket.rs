use crate::input::Input;
use crate::state::ConnId;
use crate::store::locked;
use crate::traits::PluginSocket;
use hera_proto::frame::{frame_bounds, FrameError};
use hera_proto::message::Request;
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// The number of frames that can wait for one plugin. A frame more closes the connection.
const OUTBOUND_QUEUE: usize = 256;

/// The time that the write of one frame can take. After that the connection ends.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// The wait after an error of `accept`.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// The most bytes that one read takes from a plugin.
const READ_CHUNK: usize = 8192;

/// The most bytes that can stand in front of the `{` of a frame: the digits of the size, with
/// room for zeros in front.
const MAX_PREFIX: usize = 32;

/// Why the bytes of a peer are not a list of requests.
#[derive(Debug, PartialEq, thiserror::Error)]
enum ReadError {
    /// The decoder refused the bytes.
    #[error("bad frame: {0}")]
    Frame(#[from] FrameError),
    /// The payload of a frame is not a request.
    #[error("the payload is not a request")]
    Json,
    /// More than [`MAX_PREFIX`] bytes arrived and no payload started.
    #[error("no size and no payload after 32 bytes")]
    NoFrame,
}

/// Turns the bytes of one connection into requests. It does no I/O.
#[derive(Debug, Default)]
struct FrameReader {
    /// The bytes that arrived and are not used yet.
    buf: Vec<u8>,
}

impl FrameReader {
    /// Adds bytes that arrived.
    fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Gives the next complete request, or `None` when the buffer holds no complete frame.
    ///
    /// After an error, do not use the reader again.
    fn next_request(&mut self) -> Result<Option<Request>, ReadError> {
        match frame_bounds(&self.buf)? {
            Some((start, end)) => {
                let request = self
                    .buf
                    .get(start..end)
                    .and_then(|payload| serde_json::from_slice(payload).ok());
                self.buf.drain(..end);
                request.map(Some).ok_or(ReadError::Json)
            }
            None => {
                // The decoder skips line ends in front of a frame, so they can go now. A peer
                // that sends only line ends then does not fill the buffer.
                let line_ends = self
                    .buf
                    .iter()
                    .take_while(|byte| matches!(byte, b'\n' | b'\r'))
                    .count();
                self.buf.drain(..line_ends);
                // A frame has its `{` within the first bytes. Without one, the decoder would
                // answer "not complete yet" for ever, for example to a peer that sends digits.
                let prefix = self.buf.get(..=MAX_PREFIX);
                if prefix.is_some_and(|prefix| !prefix.contains(&b'{')) {
                    return Err(ReadError::NoFrame);
                }
                Ok(None)
            }
        }
    }
}

/// Why a connection ended. The log line of a disconnect shows it.
#[derive(Debug, thiserror::Error)]
enum Cause {
    /// The peer closed the stream.
    #[error("the peer closed the stream")]
    Eof,
    /// A read gave an I/O error.
    #[error("read error: {0}")]
    ReadFailed(std::io::ErrorKind),
    /// The peer sent bytes that are not a frame with a request.
    #[error("protocol error: {0}")]
    Protocol(ReadError),
    /// The core closed the connection: the runtime asked for it, or the queue was full.
    #[error("closed by the core")]
    Closed,
    /// A write gave an I/O error.
    #[error("write error: {0}")]
    WriteFailed(std::io::ErrorKind),
    /// The plugin did not take a frame within [`WRITE_TIMEOUT`].
    #[error("the plugin did not take a frame in time")]
    WriteTimeout,
    /// The inbound channel is closed.
    #[error("the runtime is gone")]
    RuntimeGone,
}

/// The sending ends of the outbound queues, by connection.
type Table = HashMap<ConnId, mpsc::Sender<Vec<u8>>>;

/// The table of open connections: what the runtime uses to reach a plugin.
///
/// Each connection has a queue of at most 256 frames. [`PluginSocket::send`] never waits: when
/// the queue of a connection is full, the plugin is too slow, and the connection is closed. The
/// write of one frame has 10 seconds; after that the connection ends. A copy of a `Writers` value
/// shares the table.
#[derive(Debug, Clone, Default)]
pub struct Writers {
    table: Arc<Mutex<Table>>,
}

impl Writers {
    /// Makes the queue of a new connection and gives its receiving end.
    fn register(&self, conn: ConnId) -> mpsc::Receiver<Vec<u8>> {
        let (sender, receiver) = mpsc::channel(OUTBOUND_QUEUE);
        locked(&self.table).insert(conn, sender);
        receiver
    }
}

impl PluginSocket for Writers {
    fn send(&self, conn: ConnId, frame: Vec<u8>) {
        let mut table = locked(&self.table);
        let Some(sender) = table.get(&conn) else {
            return;
        };
        match sender.try_send(frame) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                // The plugin does not take its frames. Waiting would stop the runtime, and
                // dropping one frame would leave a hole in the stream, so the connection goes.
                table.remove(&conn);
                tracing::warn!(
                    conn,
                    "the queue of the plugin is full; closing the connection"
                );
            }
            // The task of the connection has ended and removes the entry itself.
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    fn close(&self, conn: ConnId) {
        // Dropping the sending end tells the task of the connection to stop.
        locked(&self.table).remove(&conn);
    }
}

/// The server that plugins connect to.
///
/// It gives each connection a number, turns the bytes of the plugin into [`Input`] values for the
/// runtime, and writes the frames that the runtime gives to [`Writers`]. For each connection the
/// runtime gets one [`Input::PluginConnected`], then the requests in the order of the plugin,
/// then one [`Input::PluginDisconnected`], and nothing after that.
///
/// The limits of one connection: the server holds at most 32 bytes and one frame of
/// [`MAX_FRAME`](hera_proto::frame::MAX_FRAME) bytes that the plugin sent and the runtime did not
/// take yet; 256 frames can wait for the plugin; the write of one frame has 10 seconds. A
/// connection that goes over a limit ends.
///
/// A copy of a server shares the numbers and the table of connections.
#[derive(Debug, Clone)]
pub struct SocketServer {
    inbound: mpsc::Sender<Input>,
    writers: Writers,
    next_id: Arc<AtomicU64>,
}

impl SocketServer {
    /// Makes a server that sends its inputs to `inbound`.
    pub fn new(inbound: mpsc::Sender<Input>) -> Self {
        Self {
            inbound,
            writers: Writers::default(),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Gives the table of connections, for the runtime.
    pub fn writers(&self) -> Writers {
        self.writers.clone()
    }

    /// Accepts connections on `listener`, for ever, and starts one task for each.
    ///
    /// An error of `accept` is about one connection, or about a lack of file descriptors. It is
    /// logged, and the loop goes on after a short wait. No error ends the server.
    pub async fn run(self, listener: TcpListener) {
        // This function only joins the listener to the loop, so that the tests of the loop need
        // no real socket.
        self.accept_loop(|| async { listener.accept().await.map(|(stream, _address)| stream) })
            .await;
    }

    /// The accept loop, over any source of connections. `accept` gives the next connection.
    async fn accept_loop<S, F, Fut>(self, mut accept: F)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        F: FnMut() -> Fut,
        Fut: Future<Output = io::Result<S>>,
    {
        loop {
            match accept().await {
                Ok(stream) => {
                    let server = self.clone();
                    tokio::spawn(async move { server.serve(stream).await });
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot accept a plugin connection");
                    // Without file descriptors, `accept` fails at once each time. The wait keeps
                    // the loop from using a full processor core.
                    tokio::time::sleep(ACCEPT_RETRY).await;
                }
            }
        }
    }

    /// Handles one connection until it ends.
    async fn serve<S>(&self, mut stream: S)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        // The connection is in the table before the runtime hears of it, so the runtime can
        // send as soon as it sees `PluginConnected`.
        let mut outbound = self.writers.register(id);
        tracing::info!(conn = id, "plugin connected");

        let cause = if self.inbound.send(Input::PluginConnected(id)).await.is_ok() {
            self.exchange(id, &mut stream, &mut outbound).await
        } else {
            Cause::RuntimeGone
        };

        self.writers.close(id);
        // Dropping the stream closes it for the peer.
        drop(stream);
        tracing::info!(conn = id, %cause, "plugin disconnected");
        // This is the last thing the task does, so no input for the connection follows it. If
        // the runtime is gone, nobody is left to tell.
        let _ = self.inbound.send(Input::PluginDisconnected(id)).await;
    }

    /// Passes requests to the runtime and frames to the plugin, until the connection must end.
    /// Gives the cause of the end.
    async fn exchange<S>(
        &self,
        id: ConnId,
        stream: &mut S,
        outbound: &mut mpsc::Receiver<Vec<u8>>,
    ) -> Cause
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut reader = FrameReader::default();
        let mut chunk = vec![0u8; READ_CHUNK];
        loop {
            // The task reads and writes in turn, never both at once. `select!` drops the future
            // of the read before it runs a branch, so a branch can use the stream. Both futures
            // can be dropped without loss of data.
            tokio::select! {
                read = stream.read(&mut chunk) => {
                    // After a close, bytes of the peer give no request.
                    if outbound.is_closed() {
                        return Cause::Closed;
                    }
                    let bytes = match read {
                        Ok(0) => return Cause::Eof,
                        Ok(count) => chunk.get(..count).unwrap_or_default(),
                        Err(error) => return Cause::ReadFailed(error.kind()),
                    };
                    reader.extend(bytes);
                    loop {
                        match reader.next_request() {
                            Ok(Some(request)) => {
                                // A full channel makes the task wait here. It then reads no
                                // more, so the plugin cannot send faster than the runtime works.
                                let input = Input::PluginRequest(id, request);
                                if self.inbound.send(input).await.is_err() {
                                    return Cause::RuntimeGone;
                                }
                            }
                            Ok(None) => break,
                            Err(error) => return Cause::Protocol(error),
                        }
                    }
                }
                frame = outbound.recv() => {
                    // After a close, the frames that are left in the queue are dropped.
                    let frame = match frame {
                        Some(frame) if !outbound.is_closed() => frame,
                        _ => return Cause::Closed,
                    };
                    match timeout(WRITE_TIMEOUT, stream.write_all(&frame)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => return Cause::WriteFailed(error.kind()),
                        Err(_) => return Cause::WriteTimeout,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use hera_proto::frame::{encode_frame, MAX_FRAME};
    use serde_json::{json, Value};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::task::JoinHandle;
    use tokio::time::Instant;

    fn request(action: &str, params: Vec<Value>) -> Request {
        Request {
            action: action.to_owned(),
            params,
        }
    }

    fn hello() -> Request {
        request("hello", vec![json!("token"), json!("ping")])
    }

    fn frame(request: &Request) -> Vec<u8> {
        encode_frame(&serde_json::to_string(request).unwrap())
    }

    /// Gives all requests that the reader holds now.
    fn drain(reader: &mut FrameReader) -> Result<Vec<Request>, ReadError> {
        let mut requests = Vec::new();
        while let Some(request) = reader.next_request()? {
            requests.push(request);
        }
        Ok(requests)
    }

    #[test]
    fn reader_gives_one_request_for_one_frame() {
        let mut reader = FrameReader::default();
        reader.extend(&frame(&hello()));
        assert_eq!(reader.next_request(), Ok(Some(hello())));
        assert_eq!(reader.next_request(), Ok(None));
    }

    #[test]
    fn reader_waits_for_the_last_byte() {
        let mut reader = FrameReader::default();
        let bytes = frame(&hello());
        let (last, front) = bytes.split_last().unwrap();
        for byte in front {
            reader.extend(&[*byte]);
            assert_eq!(reader.next_request(), Ok(None));
        }
        reader.extend(&[*last]);
        assert_eq!(reader.next_request(), Ok(Some(hello())));
    }

    #[test]
    fn reader_gives_two_requests_in_order() {
        let mut reader = FrameReader::default();
        let second = request("rooms", vec![]);
        let mut bytes = frame(&hello());
        bytes.extend(frame(&second));
        reader.extend(&bytes);
        assert_eq!(drain(&mut reader), Ok(vec![hello(), second]));
    }

    #[test]
    fn reader_skips_line_ends() {
        let mut reader = FrameReader::default();
        let second = request("rooms", vec![]);
        let mut bytes = b"\r\n".to_vec();
        bytes.extend(frame(&hello()));
        bytes.extend(b"\n\n");
        bytes.extend(frame(&second));
        bytes.extend(b"\n");
        reader.extend(&bytes);
        assert_eq!(drain(&mut reader), Ok(vec![hello(), second]));
    }

    #[test]
    fn reader_refuses_a_bad_frame() {
        let mut reader = FrameReader::default();
        reader.extend(b"x{}");
        assert_eq!(
            reader.next_request(),
            Err(ReadError::Frame(FrameError::Unexpected(b'x')))
        );

        let mut reader = FrameReader::default();
        reader.extend(b"1048577{");
        assert_eq!(
            reader.next_request(),
            Err(ReadError::Frame(FrameError::Oversize))
        );
    }

    #[test]
    fn reader_refuses_a_payload_that_is_not_a_request() {
        let mut reader = FrameReader::default();
        let mut bytes = frame(&hello());
        bytes.extend(encode_frame(r#"{"x":1}"#));
        reader.extend(&bytes);
        assert_eq!(reader.next_request(), Ok(Some(hello())));
        assert_eq!(reader.next_request(), Err(ReadError::Json));
    }

    #[test]
    fn reader_refuses_digits_without_a_payload() {
        let mut reader = FrameReader::default();
        reader.extend(&[b'1'; MAX_PREFIX]);
        assert_eq!(reader.next_request(), Ok(None));
        reader.extend(b"1");
        assert_eq!(reader.next_request(), Err(ReadError::NoFrame));
    }

    #[test]
    fn reader_takes_the_largest_frame_in_pieces() {
        // The payload is `{"do":"`, the action and `"}`: exactly MAX_FRAME bytes.
        let action = "a".repeat(MAX_FRAME - 9);
        let big = request(&action, vec![]);
        let payload = format!(r#"{{"do":"{action}"}}"#);
        assert_eq!(payload.len(), MAX_FRAME);
        let bytes = encode_frame(&payload);

        let mut reader = FrameReader::default();
        let mut requests = Vec::new();
        for piece in bytes.chunks(8192) {
            reader.extend(piece);
            requests.extend(drain(&mut reader).unwrap());
        }
        assert_eq!(requests, vec![big]);
    }

    #[test]
    fn reader_does_not_keep_line_ends() {
        let mut reader = FrameReader::default();
        let piece = [b'\n'; 8192];
        for _ in 0..256 {
            reader.extend(&piece);
            assert_eq!(reader.next_request(), Ok(None));
        }
        reader.extend(&frame(&hello()));
        assert_eq!(reader.next_request(), Ok(Some(hello())));
    }

    #[test]
    fn writers_close_a_connection_whose_queue_is_full() {
        let writers = Writers::default();
        let mut receiver = writers.register(1);
        for number in 0..OUTBOUND_QUEUE {
            writers.send(1, vec![number as u8]);
        }
        assert_eq!(receiver.len(), OUTBOUND_QUEUE);
        assert!(!receiver.is_closed());

        writers.send(1, b"one too many".to_vec());
        assert!(locked(&writers.table).is_empty());
        assert!(receiver.is_closed());
        for number in 0..OUTBOUND_QUEUE {
            assert_eq!(receiver.blocking_recv(), Some(vec![number as u8]));
        }
        assert_eq!(receiver.blocking_recv(), None);
    }

    #[test]
    fn writers_ignore_a_connection_that_does_not_exist() {
        let writers = Writers::default();
        writers.send(9, b"frame".to_vec());
        writers.close(9);
        assert!(locked(&writers.table).is_empty());

        let receiver = writers.register(1);
        writers.close(1);
        writers.close(1);
        assert!(locked(&writers.table).is_empty());
        assert!(receiver.is_closed());
    }

    /// xorshift64: a small generator of pseudo-random numbers. The same start gives the same run.
    /// A copy of the one in the tests of `store.rs`.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn reader_gives_the_same_requests_for_random_pieces() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut sent = Vec::new();
        let mut bytes = Vec::new();
        for _ in 0..200 {
            let mut params = Vec::new();
            for _ in 0..next(&mut state) % 4 {
                let number = next(&mut state);
                params.push(if number % 2 == 0 {
                    json!(number % 1000)
                } else {
                    json!(format!("text {number} \n é"))
                });
            }
            let one = request(&format!("action{}", next(&mut state) % 10), params);
            if next(&mut state) % 5 == 0 {
                bytes.extend(b"\r\n");
            }
            bytes.extend(frame(&one));
            sent.push(one);
        }

        let mut reader = FrameReader::default();
        let mut got = Vec::new();
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let size = (next(&mut state) % 64 + 1) as usize;
            let (piece, tail) = rest.split_at(size.min(rest.len()));
            reader.extend(piece);
            got.extend(drain(&mut reader).unwrap());
            rest = tail;
        }
        assert_eq!(got, sent);
    }

    /// Waits for `future`, but not for ever: a fault then fails the test and does not hang it.
    /// The clock of the connection cases is virtual, so the hour costs no time.
    async fn within<T>(future: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(3600), future)
            .await
            .unwrap()
    }

    /// The next input that the runtime would get.
    async fn input(inbound: &mut mpsc::Receiver<Input>) -> Input {
        within(inbound.recv()).await.unwrap()
    }

    /// A server, and the receiving end of its inbound channel with room for `room` inputs.
    fn server(room: usize) -> (SocketServer, mpsc::Receiver<Input>) {
        let (sender, receiver) = mpsc::channel(room);
        (SocketServer::new(sender), receiver)
    }

    /// Starts `serve` on an in-memory stream with a buffer of `buffer` bytes. Gives the end of
    /// the plugin, and the task.
    fn connect(server: &SocketServer, buffer: usize) -> (DuplexStream, JoinHandle<()>) {
        let (client, stream) = tokio::io::duplex(buffer);
        let server = server.clone();
        let task = tokio::spawn(async move { server.serve(stream).await });
        (client, task)
    }

    /// All bytes that the plugin gets until the end of the stream.
    async fn read_to_end(client: &mut DuplexStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        within(client.read_to_end(&mut bytes)).await.unwrap();
        bytes
    }

    /// The task has ended, and the runtime gets nothing more.
    async fn assert_nothing_more(task: JoinHandle<()>, inbound: &mut mpsc::Receiver<Input>) {
        within(task).await.unwrap();
        assert_eq!(inbound.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    }

    const BUFFER: usize = 64 * 1024;

    #[tokio::test(start_paused = true)]
    async fn connection_gives_connect_request_disconnect() {
        let (server, mut inbound) = server(16);
        let (mut client, task) = connect(&server, BUFFER);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));

        let bytes = frame(&hello());
        let (front, back) = bytes.split_at(10);
        client.write_all(front).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
        client.write_all(back).await.unwrap();
        assert_eq!(input(&mut inbound).await, Input::PluginRequest(1, hello()));

        drop(client);
        assert_eq!(input(&mut inbound).await, Input::PluginDisconnected(1));
        assert_nothing_more(task, &mut inbound).await;
        assert!(locked(&server.writers().table).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn connection_numbers_are_separate() {
        let (server, mut inbound) = server(16);
        let (mut first, _first_task) = connect(&server, BUFFER);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));
        let (mut second, _second_task) = connect(&server, BUFFER);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(2));

        server.writers().send(2, b"for two".to_vec());
        let mut bytes = [0u8; 7];
        within(second.read_exact(&mut bytes)).await.unwrap();
        assert_eq!(&bytes, b"for two");

        server.writers().close(1);
        assert_eq!(read_to_end(&mut first).await, b"");
    }

    #[tokio::test(start_paused = true)]
    async fn connection_writes_frames_in_order() {
        let (server, mut inbound) = server(16);
        let (mut client, _task) = connect(&server, BUFFER);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));

        server.writers().send(1, b"first,".to_vec());
        server.writers().send(1, b"second".to_vec());
        let mut bytes = [0u8; 12];
        within(client.read_exact(&mut bytes)).await.unwrap();
        assert_eq!(&bytes, b"first,second");
    }

    #[tokio::test(start_paused = true)]
    async fn connection_drops_frames_and_bytes_after_a_close() {
        let (server, mut inbound) = server(16);
        // Without the check after a read, the result depends on the branch that `select!` takes
        // first, so one round is not enough.
        for id in 1..=50 {
            let (mut client, task) = connect(&server, BUFFER);
            assert_eq!(input(&mut inbound).await, Input::PluginConnected(id));

            server.writers().send(id, b"frame".to_vec());
            server.writers().close(id);
            client.write_all(&frame(&hello())).await.unwrap();

            assert_eq!(read_to_end(&mut client).await, b"");
            assert_eq!(input(&mut inbound).await, Input::PluginDisconnected(id));
            assert_nothing_more(task, &mut inbound).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn connection_ends_for_bytes_that_are_not_a_frame() {
        let (server, mut inbound) = server(16);
        let wrong: [Vec<u8>; 3] = [
            b"GET / HTTP/1.1\r\n\r\n".to_vec(),
            vec![b'1'; MAX_PREFIX + 1],
            encode_frame(r#"{"x":1}"#),
        ];
        for (id, bytes) in (1..).zip(wrong) {
            let (mut client, task) = connect(&server, BUFFER);
            assert_eq!(input(&mut inbound).await, Input::PluginConnected(id));
            client.write_all(&bytes).await.unwrap();

            assert_eq!(read_to_end(&mut client).await, b"");
            assert_eq!(input(&mut inbound).await, Input::PluginDisconnected(id));
            assert_nothing_more(task, &mut inbound).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn connection_ends_when_a_write_takes_too_long() {
        let (server, mut inbound) = server(16);
        // The plugin never reads, and the stream holds 64 bytes.
        let (_client, _task) = connect(&server, 64);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));

        let start = Instant::now();
        server.writers().send(1, vec![b'a'; 1024]);
        assert_eq!(input(&mut inbound).await, Input::PluginDisconnected(1));
        let waited = start.elapsed();
        assert!(waited >= WRITE_TIMEOUT, "{waited:?}");
        assert!(
            waited < WRITE_TIMEOUT + Duration::from_secs(1),
            "{waited:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn connection_disconnect_comes_last_when_the_runtime_is_slow() {
        let (server, mut inbound) = server(1);
        let (mut client, task) = connect(&server, BUFFER);
        let second = request("rooms", vec![]);
        let third = request("is_admin", vec![json!("@a:hs")]);
        let mut bytes = frame(&hello());
        bytes.extend(frame(&second));
        bytes.extend(frame(&third));
        client.write_all(&bytes).await.unwrap();

        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));
        // After the first request, the task has read all three and waits for room.
        assert_eq!(input(&mut inbound).await, Input::PluginRequest(1, hello()));
        server.writers().close(1);

        assert_eq!(input(&mut inbound).await, Input::PluginRequest(1, second));
        assert_eq!(input(&mut inbound).await, Input::PluginRequest(1, third));
        assert_eq!(input(&mut inbound).await, Input::PluginDisconnected(1));
        assert_nothing_more(task, &mut inbound).await;
    }

    #[tokio::test(start_paused = true)]
    async fn connection_ends_when_the_runtime_is_gone() {
        let (server, inbound) = server(16);
        drop(inbound);
        let (_client, task) = connect(&server, BUFFER);
        within(task).await.unwrap();
        assert!(locked(&server.writers().table).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn connection_ends_when_the_runtime_goes_while_it_is_open() {
        let (server, mut inbound) = server(16);
        let (mut client, task) = connect(&server, BUFFER);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));

        drop(inbound);
        client.write_all(&frame(&hello())).await.unwrap();
        within(task).await.unwrap();
        assert!(locked(&server.writers().table).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn connection_ends_at_once_when_its_queue_is_full() {
        let (server, mut inbound) = server(16);
        let (_client, task) = connect(&server, 64);
        assert_eq!(input(&mut inbound).await, Input::PluginConnected(1));

        let start = Instant::now();
        for _ in 0..=OUTBOUND_QUEUE {
            server.writers().send(1, b"frame".to_vec());
        }
        assert_eq!(input(&mut inbound).await, Input::PluginDisconnected(1));
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_nothing_more(task, &mut inbound).await;
        assert!(locked(&server.writers().table).is_empty());
    }

    /// An accept source for the tests: it gives what the test sends, and never ends.
    fn accepts(
        source: mpsc::Receiver<io::Result<tokio::io::DuplexStream>>,
    ) -> impl FnMut() -> std::pin::Pin<
        Box<dyn Future<Output = io::Result<tokio::io::DuplexStream>> + Send>,
    > {
        let source = Arc::new(tokio::sync::Mutex::new(source));
        move || {
            let source = Arc::clone(&source);
            Box::pin(async move {
                match source.lock().await.recv().await {
                    Some(result) => result,
                    None => std::future::pending().await,
                }
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn accept_loop_serves_each_connection() {
        let (server, mut inbound) = server(16);
        let writers = server.writers();
        let (give, source) = mpsc::channel(4);
        tokio::spawn(server.accept_loop(accepts(source)));

        let (mut first, theirs) = tokio::io::duplex(1024);
        give.send(Ok(theirs)).await.unwrap();
        assert_eq!(
            within(inbound.recv()).await,
            Some(Input::PluginConnected(1))
        );
        let (_second, theirs) = tokio::io::duplex(1024);
        give.send(Ok(theirs)).await.unwrap();
        assert_eq!(
            within(inbound.recv()).await,
            Some(Input::PluginConnected(2))
        );

        within(first.write_all(&frame(&hello()))).await.unwrap();
        assert_eq!(
            within(inbound.recv()).await,
            Some(Input::PluginRequest(1, hello()))
        );
        writers.send(1, b"answer".to_vec());
        let mut bytes = [0u8; 6];
        within(first.read_exact(&mut bytes)).await.unwrap();
        assert_eq!(&bytes, b"answer");

        drop(first);
        assert_eq!(
            within(inbound.recv()).await,
            Some(Input::PluginDisconnected(1))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn accept_loop_waits_after_an_error_and_goes_on() {
        let (server, mut inbound) = server(16);
        let (give, source) = mpsc::channel(4);
        let started = tokio::time::Instant::now();
        tokio::spawn(server.accept_loop(accepts(source)));

        give.send(Err(io::Error::other("no file descriptors")))
            .await
            .unwrap();
        let (_plugin, theirs) = tokio::io::duplex(1024);
        give.send(Ok(theirs)).await.unwrap();

        assert_eq!(
            within(inbound.recv()).await,
            Some(Input::PluginConnected(1))
        );
        assert_eq!(started.elapsed(), ACCEPT_RETRY);
    }
}
