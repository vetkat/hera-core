use crate::traits::PropertyStore;
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Takes the lock, also when it is poisoned.
///
/// Each store method does one map operation or one SQL statement under the lock, so no rule of a
/// store spans two steps that a panic could separate. The data of a poisoned lock is safe to use.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`PropertyStore`](crate::traits::PropertyStore) that keeps its data in memory, for tests.
///
/// It implements the contract of the trait in the plainest way, so the tests use it as the
/// reference for [`SqliteStore`].
#[derive(Debug, Default)]
pub struct MemStore {
    inner: Mutex<BTreeMap<String, String>>,
}

#[async_trait]
impl PropertyStore for MemStore {
    async fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(locked(&self.inner).get(key).cloned())
    }

    async fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        locked(&self.inner).insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        locked(&self.inner).remove(key);
        Ok(())
    }

    async fn keys(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        Ok(locked(&self.inner)
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    async fn missing_key_gives_nothing(store: &dyn PropertyStore) {
        assert_eq!(store.get("ping.count").await.unwrap(), None);
    }

    async fn set_then_get(store: &dyn PropertyStore) {
        store.set("ping.count", "1").await.unwrap();
        assert_eq!(store.get("ping.count").await.unwrap(), Some("1".into()));
        store.set("ping.count", "2").await.unwrap();
        assert_eq!(store.get("ping.count").await.unwrap(), Some("2".into()));
        store.set("ping.empty", "").await.unwrap();
        assert_eq!(store.get("ping.empty").await.unwrap(), Some(String::new()));
    }

    async fn delete_removes(store: &dyn PropertyStore) {
        store.set("ping.count", "1").await.unwrap();
        store.delete("ping.count").await.unwrap();
        assert_eq!(store.get("ping.count").await.unwrap(), None);
        store.delete("ping.never").await.unwrap();
    }

    async fn keys_of_one_plugin_sorted(store: &dyn PropertyStore) {
        store.set("pong.count", "1").await.unwrap();
        store.set("ping.name", "bob").await.unwrap();
        store.set("ping.count", "1").await.unwrap();
        assert_eq!(
            store.keys("ping.").await.unwrap(),
            strings(&["ping.count", "ping.name"])
        );
    }

    async fn wildcards_are_literal(store: &dyn PropertyStore) {
        store.set("a_b.x", "1").await.unwrap();
        store.set("axb.y", "1").await.unwrap();
        assert_eq!(store.keys("a_b.").await.unwrap(), strings(&["a_b.x"]));
        store.set("a%.x", "1").await.unwrap();
        store.set("abc.y", "1").await.unwrap();
        assert_eq!(store.keys("a%.").await.unwrap(), strings(&["a%.x"]));
    }

    async fn case_matters(store: &dyn PropertyStore) {
        store.set("ping.x", "1").await.unwrap();
        store.set("PING.y", "1").await.unwrap();
        assert_eq!(store.keys("ping.").await.unwrap(), strings(&["ping.x"]));
    }

    async fn empty_prefix_gives_all(store: &dyn PropertyStore) {
        store.set("pong.b", "1").await.unwrap();
        store.set("ping.a", "1").await.unwrap();
        store.set("PING.c", "1").await.unwrap();
        assert_eq!(
            store.keys("").await.unwrap(),
            strings(&["PING.c", "ping.a", "pong.b"])
        );
    }

    async fn zero_byte_and_non_ascii(store: &dyn PropertyStore) {
        store.set("a\0b", "1").await.unwrap();
        store.set("a\0c", "2").await.unwrap();
        assert_eq!(store.get("a\0b").await.unwrap(), Some("1".into()));
        assert_eq!(store.get("a\0c").await.unwrap(), Some("2".into()));
        assert_eq!(store.keys("a\0b").await.unwrap(), strings(&["a\0b"]));
        assert_eq!(store.keys("a\0").await.unwrap(), strings(&["a\0b", "a\0c"]));
        store.set("é.x", "1").await.unwrap();
        store.set("e.x", "1").await.unwrap();
        assert_eq!(store.keys("é.").await.unwrap(), strings(&["é.x"]));
        assert_eq!(
            store.keys("").await.unwrap().last().map(String::as_str),
            Some("é.x")
        );
    }

    /// One test function per shared case, for the store that `$new` makes.
    macro_rules! shared_cases {
        ($new:expr, $($test:ident => $case:ident),+ $(,)?) => {
            $(
                #[tokio::test]
                async fn $test() {
                    $case(&$new).await;
                }
            )+
        };
    }

    shared_cases!(
        MemStore::default(),
        mem_missing_key_gives_nothing => missing_key_gives_nothing,
        mem_set_then_get => set_then_get,
        mem_delete_removes => delete_removes,
        mem_keys_of_one_plugin_sorted => keys_of_one_plugin_sorted,
        mem_wildcards_are_literal => wildcards_are_literal,
        mem_case_matters => case_matters,
        mem_empty_prefix_gives_all => empty_prefix_gives_all,
        mem_zero_byte_and_non_ascii => zero_byte_and_non_ascii,
    );
}
