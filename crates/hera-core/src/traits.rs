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
