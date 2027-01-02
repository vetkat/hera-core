//! The reference plugin of Hera. It answers the command `ping` with `pong`.
//!
//! The plugin has two jobs. It shows that the core, the protocol and the SDK [`hera_rs`] work
//! as one program. It is also the example that an author of a plugin copies:
//!
//! - [`answer`] is the logic. It is pure: an event goes in, and a reply or nothing comes out.
//! - [`serve`] works on one connection. It registers the command and gives each event to
//!   `answer`.
//! - [`Config`] reads the environment.
//! - `main.rs` connects, connects again after a connection ended, and stops on a signal.
//!
//! The design is `docs/designs/ping-plugin.md` in the repository.
#![deny(missing_docs)]

mod config;

pub use config::{Config, ConfigError, Lookup};

use hera_rs::{CommandOptions, Error, Plugin, PluginEvent};
use std::convert::Infallible;
use tokio::io::{AsyncRead, AsyncWrite};

/// The keyword of the command of this plugin.
const KEYWORD: &str = "ping";

/// The text of the answer.
const ANSWER: &str = "pong";

/// A reply that the plugin wants to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The id of the room.
    pub room: String,
    /// The id of the event that the reply is for.
    pub event_id: String,
    /// The text of the reply.
    pub body: String,
}

/// The reply of the plugin to an event, if it has one.
///
/// The command `ping` gets `pong`, as a reply to the message that holds the command. The
/// arguments of the command change nothing. Each other event gets no reply.
pub fn answer(event: &PluginEvent) -> Option<Reply> {
    match event {
        PluginEvent::Command {
            keyword,
            room,
            event_id,
            ..
        } if keyword == KEYWORD => Some(Reply {
            room: room.clone(),
            event_id: event_id.clone(),
            body: ANSWER.to_owned(),
        }),
        _ => None,
    }
}

/// Works on one connection until it ends: registers the command `ping`, and answers each
/// event with [`answer`].
///
/// A command needs no subscription. The core sends it to the plugin that registered it.
///
/// # Errors
///
/// The function returns only with an error, because a connection has no good end.
///
/// - An error for which [`Error::is_fatal`] is true: the connection ended. Connect again and
///   call `serve` again.
/// - Each other error: the core refused the registration. A new connection does not help.
pub async fn serve<S>(plugin: &mut Plugin<S>) -> Result<Infallible, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // The commands belong to a connection in the core, so each new connection registers again.
    // The default options: each user, in each room of the bot.
    plugin
        .register_command(KEYWORD, &CommandOptions::default())
        .await?;
    loop {
        let event = plugin.next_event().await?;
        let Some(reply) = answer(&event) else {
            continue;
        };
        match plugin
            .reply(&reply.room, &reply.event_id, &reply.body)
            .await
        {
            Ok(()) => {}
            Err(error) if error.is_fatal() => return Err(error),
            // The core answered with a failure, such as `busy` when its queue of sends is
            // full. This plugin drops the reply on purpose: a `pong` that comes a minute late
            // helps nobody. A plugin whose reply matters keeps it and sends it again later.
            Err(error) => tracing::warn!(%error, "the core did not take the reply"),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use hera_proto::frame::frame_bounds;
    use hera_proto::message::{encode_event, encode_response, Event, Request, Response};
    use hera_rs::Hello;
    use serde_json::{json, Value};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::task::JoinHandle;

    const ROOM: &str = "!r:hs";

    fn command(keyword: &str, args: &[&str], event_id: &str) -> PluginEvent {
        PluginEvent::Command {
            keyword: keyword.into(),
            room: ROOM.into(),
            sender: "@u:hs".into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            event_id: event_id.into(),
            sender_is_admin: false,
        }
    }

    #[test]
    fn the_command_ping_gets_pong_as_a_reply_to_its_message() {
        assert_eq!(
            answer(&command("ping", &[], "$e")),
            Some(Reply {
                room: ROOM.into(),
                event_id: "$e".into(),
                body: "pong".into(),
            })
        );
    }

    #[test]
    fn arguments_do_not_change_the_answer() {
        assert_eq!(
            answer(&command("ping", &["a", "b"], "$e")),
            answer(&command("ping", &[], "$e"))
        );
    }

    #[test]
    fn each_other_event_gets_no_answer() {
        let message = PluginEvent::Message {
            room: ROOM.into(),
            sender: "@u:hs".into(),
            body: "!ping".into(),
            event_id: "$e".into(),
            sender_is_admin: false,
            formatted_html: None,
            thread_root: None,
        };
        let unknown = PluginEvent::Other(Event {
            event: "PING".into(),
            params: vec![],
        });
        for event in [
            command("pong", &[], "$e"),
            command("PING", &[], "$e"),
            message,
            PluginEvent::Connect,
            unknown,
        ] {
            assert_eq!(answer(&event), None, "{event:?}");
        }
    }

    /// A scripted core: the other end of a stream in memory. The test decides what it sends.
    struct Core {
        stream: DuplexStream,
        buf: Vec<u8>,
    }

    impl Core {
        /// The next request of the plugin. `None`: the plugin closed the connection.
        async fn request(&mut self) -> Option<Request> {
            loop {
                if let Some((start, end)) = frame_bounds(&self.buf).unwrap() {
                    let request = serde_json::from_slice(&self.buf[start..end]).unwrap();
                    self.buf.drain(..end);
                    return Some(request);
                }
                let mut chunk = [0u8; 4096];
                let count = self.stream.read(&mut chunk).await.unwrap();
                if count == 0 {
                    return None;
                }
                self.buf.extend_from_slice(&chunk[..count]);
            }
        }

        async fn respond(&mut self, response: Response) {
            let frame = encode_response(&response).unwrap();
            self.stream.write_all(&frame).await.unwrap();
        }

        async fn command(&mut self, event_id: &str) {
            let event = Event {
                event: "COMMAND".into(),
                params: vec![
                    json!("ping"),
                    json!(ROOM),
                    json!("@u:hs"),
                    json!([]),
                    json!(event_id),
                    json!(false),
                ],
            };
            let frame = encode_event(&event).unwrap();
            self.stream.write_all(&frame).await.unwrap();
        }
    }

    async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(5), future)
            .await
            .expect("the test waited for something that did not happen")
    }

    /// A scripted core after the hello, and `serve` in a task on the other end.
    async fn start() -> (Core, JoinHandle<hera_rs::Error>) {
        let (plugin_side, core_side) = tokio::io::duplex(64 * 1024);
        let mut core = Core {
            stream: core_side,
            buf: Vec::new(),
        };
        let hello = Hello::new("a-token-of-the-tests-0123456789abcdef", "ping", "1.0");
        let (plugin, ()) = within(async {
            tokio::join!(Plugin::handshake(plugin_side, &hello), async {
                assert_eq!(core.request().await.unwrap().action, "hello");
                core.respond(Response::ok("hello")).await;
            })
        })
        .await;
        let mut plugin = plugin.unwrap();
        let serving = tokio::spawn(async move {
            match serve(&mut plugin).await {
                Err(error) => error,
                Ok(never) => match never {},
            }
        });
        (core, serving)
    }

    /// Reads the registration of the plugin and answers `ok`.
    async fn registered(core: &mut Core) {
        let request = within(core.request()).await.unwrap();
        assert_eq!(request.action, "command");
        assert_eq!(
            Value::from(request.params),
            json!(["ping", {"admin_only": false}])
        );
        core.respond(Response::ok("command")).await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_plugin_registers_ping_and_answers_a_command() {
        let (mut core, _serving) = start().await;
        registered(&mut core).await;
        core.command("$e1").await;
        let request = within(core.request()).await.unwrap();
        assert_eq!(request.action, "reply");
        assert_eq!(Value::from(request.params), json!([ROOM, "$e1", "pong"]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_core_does_not_end_the_plugin() {
        let (mut core, serving) = start().await;
        registered(&mut core).await;
        for failure in ["busy", "another failure"] {
            core.command("$e1").await;
            within(core.request()).await.unwrap();
            core.respond(Response::fail("reply", failure)).await;
        }
        core.command("$e2").await;
        let request = within(core.request()).await.unwrap();
        assert_eq!(Value::from(request.params), json!([ROOM, "$e2", "pong"]));
        assert!(!serving.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_registration_ends_the_plugin_with_an_error_that_is_not_fatal() {
        let (mut core, serving) = start().await;
        within(core.request()).await.unwrap();
        core.respond(Response::fail("command", "no")).await;
        let error = within(serving).await.unwrap();
        assert!(!error.is_fatal(), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_the_connection_ends_the_plugin_with_a_fatal_error() {
        let (mut core, serving) = start().await;
        registered(&mut core).await;
        drop(core);
        let error = within(serving).await.unwrap();
        assert!(error.is_fatal(), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ends_during_a_reply_ends_the_plugin() {
        let (mut core, serving) = start().await;
        registered(&mut core).await;
        core.command("$e1").await;
        within(core.request()).await.unwrap();
        drop(core);
        let error = within(serving).await.unwrap();
        // The error is the one of the reply. A later call would give `Unusable`.
        assert!(matches!(error, hera_rs::Error::Closed), "{error}");
    }
}
