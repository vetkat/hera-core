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

/// A [`PropertyStore`] that keeps its data in one SQLite database.
pub struct SqliteStore {
    conn: Mutex<rusqlite::Connection>,
}

impl std::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStore").finish_non_exhaustive()
    }
}

impl SqliteStore {
    /// Opens the database file at `path`, and creates it when it does not exist.
    ///
    /// SQLite reads a path that starts with `file:` as a URI.
    pub fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        Self::init(rusqlite::Connection::open(path)?)
    }

    /// Makes a new, empty database in memory.
    pub fn open_in_memory() -> anyhow::Result<Self> {
        Self::init(rusqlite::Connection::open_in_memory()?)
    }

    fn init(conn: rusqlite::Connection) -> anyhow::Result<Self> {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS properties (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL)",
            [],
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }
}

#[async_trait]
impl PropertyStore for SqliteStore {
    async fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        let conn = locked(&self.conn);
        let mut statement = conn.prepare("SELECT value FROM properties WHERE key = ?1")?;
        let mut rows = statement.query([key])?;
        Ok(match rows.next()? {
            Some(row) => Some(row.get(0)?),
            None => None,
        })
    }

    async fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        locked(&self.conn).execute(
            "INSERT INTO properties(key, value) VALUES(?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )?;
        Ok(())
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        locked(&self.conn).execute("DELETE FROM properties WHERE key = ?1", [key])?;
        Ok(())
    }

    async fn keys(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        let conn = locked(&self.conn);
        // SQLite orders text by its bytes, as Rust orders `String`. In that order the keys with
        // one prefix are next to each other, and the first of them is the first key that is not
        // smaller than the prefix. The prefix check is done here, not in SQL, so that no
        // character is a wildcard.
        let mut statement =
            conn.prepare("SELECT key FROM properties WHERE key >= ?1 ORDER BY key")?;
        let mut rows = statement.query([prefix])?;
        let mut keys = Vec::new();
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            if !key.starts_with(prefix) {
                break;
            }
            keys.push(key);
        }
        Ok(keys)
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

    shared_cases!(
        SqliteStore::open_in_memory().unwrap(),
        sqlite_missing_key_gives_nothing => missing_key_gives_nothing,
        sqlite_set_then_get => set_then_get,
        sqlite_delete_removes => delete_removes,
        sqlite_keys_of_one_plugin_sorted => keys_of_one_plugin_sorted,
        sqlite_wildcards_are_literal => wildcards_are_literal,
        sqlite_case_matters => case_matters,
        sqlite_empty_prefix_gives_all => empty_prefix_gives_all,
        sqlite_zero_byte_and_non_ascii => zero_byte_and_non_ascii,
    );

    /// xorshift64: a small generator of pseudo-random numbers. The same start gives the same run.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// A key or prefix of 0 to 4 characters, from the characters that a faulty store gets wrong.
    fn random_text(state: &mut u64) -> String {
        const ALPHABET: [char; 8] = ['a', 'A', 'b', '_', '%', '.', '\0', 'é'];
        let length = next(state) % 5;
        (0..length)
            .map(|_| ALPHABET[(next(state) % 8) as usize])
            .collect()
    }

    #[tokio::test]
    async fn sqlite_answers_as_mem_store_on_random_operations() {
        let mem = MemStore::default();
        let sqlite = SqliteStore::open_in_memory().unwrap();
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for step in 0..2000 {
            let operation = next(&mut state) % 4;
            let text = random_text(&mut state);
            match operation {
                0 if !text.is_empty() => {
                    let value = step.to_string();
                    mem.set(&text, &value).await.unwrap();
                    sqlite.set(&text, &value).await.unwrap();
                }
                1 if !text.is_empty() => {
                    mem.delete(&text).await.unwrap();
                    sqlite.delete(&text).await.unwrap();
                }
                2 => assert_eq!(
                    sqlite.get(&text).await.unwrap(),
                    mem.get(&text).await.unwrap(),
                    "get {text:?} at step {step}"
                ),
                3 => assert_eq!(
                    sqlite.keys(&text).await.unwrap(),
                    mem.keys(&text).await.unwrap(),
                    "keys {text:?} at step {step}"
                ),
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn sqlite_keeps_data_when_opened_again() {
        // A named database in memory: no file is made. SQLite keeps it while one connection is
        // open, so `anchor` stays open to the end of the test.
        let name = "file:hera-store-reopen?mode=memory&cache=shared";
        let path = std::path::Path::new(name);
        let anchor = rusqlite::Connection::open(path).unwrap();

        let first = SqliteStore::open(path).unwrap();
        first.set("ping.count", "3").await.unwrap();
        drop(first);

        let second = SqliteStore::open(path).unwrap();
        assert_eq!(second.get("ping.count").await.unwrap(), Some("3".into()));

        let made_a_file = std::fs::read_dir(".")
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("file:hera-store-reopen")
            });
        assert!(!made_a_file);
        drop(anchor);
    }
}
