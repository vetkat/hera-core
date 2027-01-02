//! Connections over TCP, and the wait before a new try.

use crate::backoff::retry_delay;
use crate::client::{Hello, Plugin};
use crate::error::Error;
use socket2::{SockRef, TcpKeepalive};
use std::future::Future;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::Instant;

/// TCP keepalive: the time without traffic after which the system starts to probe the core.
/// The three numbers are the ones that the core uses for its side.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);

/// TCP keepalive: the time between two probes.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// TCP keepalive: the number of probes without an answer after which the connection ends.
const KEEPALIVE_PROBES: u32 = 3;

/// A connection that lasted this long was a good one: the count of failures starts again.
const LASTING: Duration = Duration::from_secs(60);

/// The time that one try of a [`Connector`] has to open a connection and to get the answer
/// to its hello.
const TRY_LIMIT: Duration = Duration::from_secs(15);

/// Opens a TCP connection to the core at `addr` and turns on TCP keepalive.
///
/// A plugin that waits for events sends nothing. Without keepalive it never learns that the
/// machine of the core failed. With it the read fails after about one minute. The function
/// logs an error of the system call and does not return it: the connection works without
/// keepalive.
async fn open(addr: &str) -> io::Result<TcpStream> {
    let stream = TcpStream::connect(addr).await?;
    let keepalive = TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL)
        .with_retries(KEEPALIVE_PROBES);
    if let Err(error) = SockRef::from(&stream).set_tcp_keepalive(&keepalive) {
        tracing::warn!(%error, "cannot turn on keepalive for the connection to the core");
    }
    Ok(stream)
}

/// Connects to the core at `addr`, such as `127.0.0.1:7878`, and sends the hello. It tries
/// once.
///
/// Call it at the start of a plugin: a wrong token gives an error at once. For a new
/// connection after the first one, use a [`Connector`].
///
/// # Errors
///
/// [`Error::Io`] when the system cannot open the connection, and the errors of
/// [`Plugin::handshake`].
pub async fn connect(addr: &str, hello: &Hello) -> Result<Plugin<TcpStream>, Error> {
    let stream = open(addr).await?;
    Plugin::handshake(stream, hello).await
}

/// What a connector knows between two calls. The stream type is free, so that the tests can
/// use streams in memory.
#[derive(Debug, Default)]
struct Retry {
    /// The tries in a row that gave no lasting connection.
    failures: u32,
    /// The time of the last good hello, until the next call takes it.
    last_hello: Option<Instant>,
}

impl Retry {
    /// Tries until a hello succeeds. `dial` opens the next connection. The steps are in the
    /// design, under "A new connection".
    async fn connect<S, D, Fut>(&mut self, hello: &Hello, mut dial: D) -> Plugin<S>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        D: FnMut() -> Fut,
        Fut: Future<Output = io::Result<S>>,
    {
        // `take`: each connection counts once. After a call that the plugin cancelled, no time
        // is here, and the count stays as it is.
        if let Some(last_hello) = self.last_hello.take() {
            if last_hello.elapsed() < LASTING {
                self.failures = self.failures.saturating_add(1);
            } else {
                self.failures = 0;
            }
        }
        loop {
            tokio::time::sleep(retry_delay(self.failures)).await;
            let one_try = async {
                let stream = dial().await?;
                Plugin::handshake(stream, hello).await
            };
            match tokio::time::timeout(TRY_LIMIT, one_try).await {
                Ok(Ok(plugin)) => {
                    self.last_hello = Some(Instant::now());
                    return plugin;
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, failures = self.failures, "cannot connect to the core");
                }
                Err(_) => {
                    tracing::warn!(
                        failures = self.failures,
                        "cannot connect to the core: no answer in 15 seconds"
                    );
                }
            }
            self.failures = self.failures.saturating_add(1);
        }
    }

    /// Drops the client `old`, and then connects as [`Retry::connect`] does.
    async fn reconnect<S, D, Fut>(&mut self, old: Plugin<S>, hello: &Hello, dial: D) -> Plugin<S>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        D: FnMut() -> Fut,
        Fut: Future<Output = io::Result<S>>,
    {
        // The core keeps the first connection of a plugin id and refuses a second one. So the
        // old connection must end before the new hello.
        drop(old);
        self.connect(hello, dial).await
    }
}

/// Connects a plugin to the core again and again, with a wait that grows.
///
/// The wait is zero for the first try. After a try that failed it is 1 second, and it doubles
/// with each failure more, up to 60 seconds. A connection that ended within 60 seconds of its
/// hello counts as a failure too, so a plugin whose connections end soon does not connect
/// without a pause. Each try has 15 seconds.
///
/// A connector cannot tell a cause that heals, such as a core that is not up yet, from one
/// that does not, such as a wrong token. It tries for ever and logs a warning for each failed
/// try. So call [`connect`] once at the start of the plugin: it returns the error.
///
/// The subscriptions and the commands belong to a connection. Subscribe and register again
/// after each new connection.
#[derive(Debug)]
pub struct Connector {
    addr: String,
    hello: Hello,
    retry: Retry,
}

impl Connector {
    /// A connector for the core at `addr`, such as `127.0.0.1:7878`.
    pub fn new(addr: &str, hello: Hello) -> Self {
        Self {
            addr: addr.to_owned(),
            hello,
            retry: Retry::default(),
        }
    }

    /// Tries until a hello succeeds, and gives the client.
    ///
    /// The plugin can cancel the call. The count of failures stays.
    ///
    /// If the plugin still has a client for the same plugin id, use
    /// [`Connector::reconnect`]: the core refuses a second connection of a plugin id.
    pub async fn connect(&mut self) -> Plugin<TcpStream> {
        let addr = self.addr.as_str();
        self.retry.connect(&self.hello, || open(addr)).await
    }

    /// Drops the client `old`, then tries until a hello succeeds, and gives the new client.
    ///
    /// The order matters. A client that is not usable still holds its connection, and the
    /// core refuses a second connection of a plugin id. This method takes the old client, so
    /// the new hello comes after the end of the old connection.
    ///
    /// The core frees the plugin id a moment after the old connection ends. So the core can
    /// refuse the first try, and the next one succeeds.
    pub async fn reconnect(&mut self, old: Plugin<TcpStream>) -> Plugin<TcpStream> {
        let addr = self.addr.as_str();
        self.retry.reconnect(old, &self.hello, || open(addr)).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::{pair, within, Core, TOKEN};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio::io::DuplexStream;
    use tokio::sync::mpsc;

    /// What the scripted core does with one try of the plugin.
    #[derive(Clone, Copy)]
    enum Try {
        /// The system cannot open the connection.
        NoConnection,
        /// The core reads the hello and closes the connection.
        Refuse,
        /// The core reads the hello and never answers.
        Silent,
        /// The core accepts the hello.
        Accept,
    }

    /// A source of streams that follows a script, and the cores of the accepted connections.
    struct Script {
        tries: Arc<Mutex<VecDeque<Try>>>,
        cores: mpsc::UnboundedReceiver<Core>,
        sender: mpsc::UnboundedSender<Core>,
    }

    impl Script {
        fn new(tries: &[Try]) -> Self {
            let (sender, cores) = mpsc::unbounded_channel();
            Self {
                tries: Arc::new(Mutex::new(tries.iter().copied().collect())),
                cores,
                sender,
            }
        }

        /// The source of streams. Each call takes the next step of the script.
        fn dial(&self) -> impl FnMut() -> std::future::Ready<io::Result<DuplexStream>> + use<> {
            let tries = Arc::clone(&self.tries);
            let sender = self.sender.clone();
            move || {
                let next = tries
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("a try past the script");
                let (stream, mut core) = pair();
                let sender = sender.clone();
                match next {
                    Try::NoConnection => {
                        return std::future::ready(Err(io::ErrorKind::ConnectionRefused.into()))
                    }
                    Try::Refuse => {
                        tokio::spawn(async move {
                            core.request().await;
                        });
                    }
                    Try::Silent => {
                        tokio::spawn(async move {
                            core.request().await;
                            std::future::pending::<()>().await;
                            drop(core);
                        });
                    }
                    Try::Accept => {
                        tokio::spawn(async move {
                            core.ok("hello").await;
                            let _ = sender.send(core);
                        });
                    }
                }
                std::future::ready(Ok(stream))
            }
        }

        fn left(&self) -> usize {
            self.tries.lock().unwrap().len()
        }
    }

    fn hello() -> Hello {
        Hello::new(TOKEN, "ping", "1.0")
    }

    /// Connects with the script and gives the seconds that it took on the paused clock.
    async fn seconds(retry: &mut Retry, script: &Script) -> (Plugin<DuplexStream>, u64) {
        let start = Instant::now();
        let plugin = tokio::time::timeout(
            Duration::from_secs(3600),
            retry.connect(&hello(), script.dial()),
        )
        .await
        .unwrap();
        assert_eq!(start.elapsed().subsec_nanos(), 0);
        (plugin, start.elapsed().as_secs())
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_try_has_no_wait() {
        let script = Script::new(&[Try::Accept]);
        let (_plugin, took) = seconds(&mut Retry::default(), &script).await;
        assert_eq!(took, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_wait_grows_after_each_failed_try() {
        let script = Script::new(&[Try::Refuse, Try::NoConnection, Try::Refuse, Try::Accept]);
        let mut retry = Retry::default();
        let (_plugin, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 1 + 2 + 4);
        assert_eq!(script.left(), 0);
        assert_eq!(retry.failures, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_try_and_then_a_good_one_cost_one_second() {
        let script = Script::new(&[Try::Refuse, Try::Accept]);
        let (_plugin, took) = seconds(&mut Retry::default(), &script).await;
        assert_eq!(took, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_core_that_never_answers_costs_the_time_limit_of_a_try() {
        let script = Script::new(&[Try::Silent, Try::Silent, Try::Accept]);
        let (_plugin, took) = seconds(&mut Retry::default(), &script).await;
        assert_eq!(took, 15 + 1 + 15 + 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ended_soon_counts_as_a_failure() {
        let script = Script::new(&[Try::Accept, Try::Accept, Try::Accept]);
        let mut retry = Retry::default();
        let (first, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 0);
        tokio::time::advance(Duration::from_millis(59_999)).await;
        drop(first);
        let (second, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 1);
        tokio::time::advance(Duration::from_secs(5)).await;
        drop(second);
        let (_third, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_lasted_a_minute_sets_the_count_to_zero() {
        let script = Script::new(&[Try::Refuse, Try::Refuse, Try::Accept, Try::Accept]);
        let mut retry = Retry::default();
        let (first, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 3);
        tokio::time::advance(Duration::from_secs(60)).await;
        drop(first);
        let (_second, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 0);
        assert_eq!(retry.failures, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_call_keeps_the_count_and_does_not_count_its_last_try() {
        let script = Script::new(&[Try::Silent, Try::Silent, Try::Accept]);
        let mut retry = Retry::default();
        // The first try fails after 15 seconds. The second one starts at 16 seconds and is
        // cancelled at 20.
        let hello = hello();
        let limit = tokio::time::timeout(
            Duration::from_secs(20),
            retry.connect(&hello, script.dial()),
        );
        assert!(limit.await.is_err());
        assert_eq!(retry.failures, 1);
        let (_plugin, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_is_judged_once_also_after_a_cancelled_call() {
        let script = Script::new(&[Try::Accept, Try::Silent, Try::Silent]);
        let mut retry = Retry::default();
        let (first, _) = seconds(&mut retry, &script).await;
        drop(first);
        let hello = hello();
        for _ in 0..2 {
            // The call waits 1 second, and the test cancels its try before the time limit.
            let limit =
                tokio::time::timeout(Duration::from_secs(5), retry.connect(&hello, script.dial()));
            assert!(limit.await.is_err());
            assert_eq!(retry.failures, 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_count_of_failures_stops_at_its_largest_value() {
        let script = Script::new(&[Try::Refuse, Try::Accept]);
        let mut retry = Retry {
            failures: u32::MAX,
            last_hello: None,
        };
        let (_plugin, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 60 + 60);
        assert_eq!(retry.failures, u32::MAX);
    }

    #[tokio::test(start_paused = true)]
    async fn a_short_connection_at_the_largest_count_does_not_wrap_the_count() {
        let script = Script::new(&[Try::Accept]);
        let mut retry = Retry {
            failures: u32::MAX,
            last_hello: Some(Instant::now()),
        };
        let (_plugin, took) = seconds(&mut retry, &script).await;
        assert_eq!(took, 60);
        assert_eq!(retry.failures, u32::MAX);
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_closes_the_old_connection_before_it_opens_a_new_one() {
        let mut script = Script::new(&[Try::Accept]);
        let mut retry = Retry::default();
        let (old, _) = seconds(&mut retry, &script).await;
        let mut old_core = script.cores.recv().await.unwrap();

        // The source of the new stream waits until the core saw the end of the old one. If
        // `reconnect` kept the old client, this would never happen.
        let (closed, mut seen) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            assert!(old_core.request().await.is_none());
            let _ = closed.send(());
        });
        let dial = move || {
            let old_is_closed = seen.try_recv().is_ok();
            async move {
                assert!(old_is_closed, "the old connection is still open");
                let (stream, mut core) = pair();
                tokio::spawn(async move {
                    core.ok("hello").await;
                    std::future::pending::<()>().await;
                    drop(core);
                });
                Ok(stream)
            }
        };
        let hello = hello();
        let mut new = within(retry.reconnect(old, &hello, dial)).await;
        // The new client has a live connection: a call on it waits and is not refused.
        let limit = tokio::time::timeout(Duration::from_secs(1), new.rooms());
        assert!(limit.await.is_err());
    }
}
