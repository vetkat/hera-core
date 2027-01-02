use crate::action::MatrixAction;
use crate::state::ConnId;
use crate::store::locked;
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The key-value store that keeps the state of plugins.
///
/// The store knows nothing about plugins: a key is plain text, compared byte for byte. The router
/// puts `<plugin_id>.` in front of each key and each prefix before the runtime calls the store.
#[async_trait]
pub trait PropertyStore: Send + Sync {
    /// Returns the value of `key`, or `None` when the key does not exist.
    async fn get(&self, key: &str) -> anyhow::Result<Option<String>>;

    /// Writes `value` under `key`. The new value replaces an old value.
    async fn set(&self, key: &str, value: &str) -> anyhow::Result<()>;

    /// Removes `key`. A key that does not exist is not an error.
    async fn delete(&self, key: &str) -> anyhow::Result<()>;

    /// Returns each stored key that starts with `prefix`, and no other key.
    ///
    /// The comparison is byte for byte: no character has a special meaning. The keys are full
    /// keys, with the prefix still in front. They come in ascending byte order. An empty
    /// prefix returns all keys.
    async fn keys(&self, prefix: &str) -> anyhow::Result<Vec<String>>;
}

/// The connections to plugins, as the runtime sees them.
///
/// Both methods return at once and return no error. The runtime never waits for a plugin.
pub trait PluginSocket: Send + Sync {
    /// Puts `frame` in the queue of connection `conn`. The socket writes the frame after the
    /// frames that it got before.
    ///
    /// If the connection does not exist, nothing happens: the connection ended or is about to
    /// end. If the queue is full, the socket drops the frame and closes the connection, as with
    /// [`PluginSocket::close`].
    fn send(&self, conn: ConnId, frame: Vec<u8>);

    /// Closes connection `conn`. The socket drops the frames that are still in its queue, and
    /// bytes that arrive after the close give no request. The runtime gets
    /// [`Input::PluginDisconnected`](crate::input::Input::PluginDisconnected) when the connection
    /// ended.
    ///
    /// A `close` of a connection that does not exist does nothing.
    fn close(&self, conn: ConnId);
}

/// The Matrix rooms, as the runtime sees them.
///
/// Both calls can ask the homeserver, so each can take up to 30 seconds. A caller that must go on
/// with other work in that time must not wait for them in its main loop.
#[async_trait]
pub trait MatrixTransport: Send + Sync {
    /// Performs one action in a room.
    ///
    /// Returns an error in these cases:
    ///
    /// - The action names a room id or an event id that is not valid.
    /// - The bot is not a member of the room.
    /// - The homeserver refuses the event.
    /// - The homeserver does not answer in time. After this error the result is not known: the
    ///   event can still reach the room.
    ///
    /// No error is a reason to stop the bot.
    async fn send(&self, action: MatrixAction) -> anyhow::Result<()>;

    /// Returns the Matrix ids of the members of `room`, in no fixed order.
    ///
    /// Returns an error for a room id that is not valid, and for a room that the bot is not
    /// joined to.
    async fn members(&self, room: &str) -> anyhow::Result<Vec<String>>;
}

/// What a [`FakeMatrix`] holds.
#[derive(Debug, Default)]
struct FakeState {
    sent: Vec<MatrixAction>,
    members: BTreeMap<String, Vec<String>>,
    failing: bool,
}

/// A [`MatrixTransport`] that records the actions and talks to no homeserver, for tests.
///
/// It does not check ids, so it accepts an action that the real client refuses. For a room that
/// the test did not set, [`MatrixTransport::members`] gives an empty list, where the real client
/// returns an error.
#[derive(Debug, Default)]
pub struct FakeMatrix {
    state: Mutex<FakeState>,
}

impl FakeMatrix {
    /// Returns the actions that the fake got, in order.
    pub fn sent(&self) -> Vec<MatrixAction> {
        locked(&self.state).sent.clone()
    }

    /// Sets the members that [`MatrixTransport::members`] gives for `room`.
    pub fn set_members(&self, room: &str, members: &[&str]) {
        let members = members.iter().map(|member| (*member).to_owned()).collect();
        locked(&self.state).members.insert(room.to_owned(), members);
    }

    /// While `failing` is true, both calls of the trait return an error and record nothing.
    pub fn set_failing(&self, failing: bool) {
        locked(&self.state).failing = failing;
    }
}

#[async_trait]
impl MatrixTransport for FakeMatrix {
    async fn send(&self, action: MatrixAction) -> anyhow::Result<()> {
        let mut state = locked(&self.state);
        if state.failing {
            anyhow::bail!("the fake is set to fail");
        }
        state.sent.push(action);
        Ok(())
    }

    async fn members(&self, room: &str) -> anyhow::Result<Vec<String>> {
        let state = locked(&self.state);
        if state.failing {
            anyhow::bail!("the fake is set to fail");
        }
        Ok(state.members.get(room).cloned().unwrap_or_default())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn message(body: &str) -> MatrixAction {
        MatrixAction::Message {
            room: "!r:hs".into(),
            body: body.into(),
        }
    }

    #[tokio::test]
    async fn fake_records_the_actions_in_order() {
        let fake = FakeMatrix::default();
        fake.send(message("one")).await.unwrap();
        fake.send(message("two")).await.unwrap();
        assert_eq!(fake.sent(), vec![message("one"), message("two")]);
    }

    #[tokio::test]
    async fn fake_gives_the_members_that_the_test_set() {
        let fake = FakeMatrix::default();
        fake.set_members("!r:hs", &["@a:hs", "@b:hs"]);
        assert_eq!(
            fake.members("!r:hs").await.unwrap(),
            vec!["@a:hs".to_owned(), "@b:hs".to_owned()]
        );
        assert!(fake.members("!other:hs").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn fake_fails_while_it_is_set_to_fail() {
        let fake = FakeMatrix::default();
        fake.set_failing(true);
        assert!(fake.send(message("lost")).await.is_err());
        assert!(fake.members("!r:hs").await.is_err());
        assert!(fake.sent().is_empty());

        fake.set_failing(false);
        fake.send(message("kept")).await.unwrap();
        assert_eq!(fake.sent(), vec![message("kept")]);
    }
}
