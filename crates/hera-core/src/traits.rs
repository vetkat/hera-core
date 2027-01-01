use crate::state::ConnId;
use async_trait::async_trait;

/// The key-value store that keeps the state of plugins.
///
/// The store knows nothing about plugins: a key is plain text, compared byte for byte. The router
/// puts `<plugin_id>.` in front of each key and each prefix before the runtime calls the store.
#[async_trait]
pub trait PropertyStore: Send + Sync {
    /// Returns the value of `key`, or `None` when the key does not exist.
    async fn get(&self, key: &str) -> anyhow::Result<Option<String>>;

    /// Writes `value` under `key`. An old value is replaced.
    async fn set(&self, key: &str, value: &str) -> anyhow::Result<()>;

    /// Removes `key`. A key that does not exist is not an error.
    async fn delete(&self, key: &str) -> anyhow::Result<()>;

    /// Returns each stored key that starts with `prefix`, and no other key.
    ///
    /// The comparison is byte for byte: no character has a special meaning. The keys are full
    /// keys, with the prefix still in front. They are sorted in ascending byte order. An empty
    /// prefix returns all keys.
    async fn keys(&self, prefix: &str) -> anyhow::Result<Vec<String>>;
}

/// The connections to plugins, as the runtime sees them.
///
/// Both methods return at once and return no error. The runtime never waits for a plugin.
pub trait PluginSocket: Send + Sync {
    /// Puts `frame` in the queue of connection `conn`. The frame is written after the frames
    /// that were given before it.
    ///
    /// If the connection does not exist, nothing happens: the connection has ended or is closing.
    /// If the queue is full, the frame is dropped and the connection is closed, as with
    /// [`PluginSocket::close`].
    fn send(&self, conn: ConnId, frame: Vec<u8>);

    /// Closes connection `conn`. Frames that are still in its queue are dropped, and bytes that
    /// arrive after the close give no request. The runtime gets
    /// [`Input::PluginDisconnected`](crate::input::Input::PluginDisconnected) when the connection
    /// has ended.
    ///
    /// A `close` of a connection that does not exist does nothing.
    fn close(&self, conn: ConnId);
}
