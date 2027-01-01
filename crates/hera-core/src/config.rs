use crate::matrix::MatrixConfig;
use crate::state::RouterState;
use matrix_sdk::ruma::{RoomId, UserId};
use std::collections::BTreeSet;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

/// The address for plugins when `HERA_LISTEN_ADDR` is not set.
const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:7878";
/// The command prefix when `HERA_COMMAND_PREFIX` is not set.
const DEFAULT_COMMAND_PREFIX: &str = "!";
/// The fewest bytes of a plugin token.
const MIN_TOKEN: usize = 32;
/// The most bytes of a plugin token. A `hello` with a longer token and a plugin id can be
/// larger than the first frame that the socket accepts.
const MAX_TOKEN: usize = 1024;

/// What the environment has for one variable name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// The variable is not set.
    Absent,
    /// The variable is set, and its value is not valid UTF-8.
    NotText,
    /// The value of the variable.
    Value(String),
}

/// Why the environment gave no configuration. The text names the variable and shows no value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// A variable that the bot needs is not set, or is empty.
    #[error("{0} is not set")]
    Missing(&'static str),
    /// The value of a variable is not valid UTF-8.
    #[error("{0} is not valid UTF-8")]
    NotText(&'static str),
    /// The value of a variable breaks the rule for it. The second field says which rule.
    #[error("{0} is not valid: {1}")]
    Invalid(&'static str, &'static str),
}

/// The configuration of the bot, read from environment variables.
///
/// Its `Debug` text shows no secret.
pub struct Config {
    /// What the Matrix client needs.
    pub matrix: MatrixConfig,
    /// The token that a plugin gives in `hello`.
    pub plugin_token: String,
    /// The path of the SQLite file of the property store.
    pub property_db: PathBuf,
    /// The address that plugins connect to.
    pub listen_addr: SocketAddr,
    /// The Matrix ids of the admins.
    pub admins: BTreeSet<String>,
    /// The room ids of the rooms that the bot works in.
    pub rooms: BTreeSet<String>,
    /// The text that a message starts with when it is a command.
    pub command_prefix: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("matrix", &self.matrix)
            .field("property_db", &self.property_db)
            .field("listen_addr", &self.listen_addr)
            .field("admins", &self.admins)
            .field("rooms", &self.rooms)
            .field("command_prefix", &self.command_prefix)
            .finish_non_exhaustive()
    }
}

/// Tells if `token` can be the plugin token: 32 to 1024 bytes, each of them printable ASCII
/// and not a space, a quote or a backslash.
///
/// Such a token has the same bytes in JSON, so its size in a `hello` is known. A line end from
/// a secret file is refused.
fn valid_token(token: &[u8]) -> bool {
    (MIN_TOKEN..=MAX_TOKEN).contains(&token.len())
        && token
            .iter()
            .all(|byte| byte.is_ascii_graphic() && *byte != b'"' && *byte != b'\\')
}

/// The value of a variable that the bot needs.
fn needed(get: &impl Fn(&str) -> Lookup, name: &'static str) -> Result<String, ConfigError> {
    optional(get, name)?.ok_or(ConfigError::Missing(name))
}

/// The value of a variable, or `None` when it is absent or empty.
fn optional(
    get: &impl Fn(&str) -> Lookup,
    name: &'static str,
) -> Result<Option<String>, ConfigError> {
    match get(name) {
        Lookup::Absent => Ok(None),
        Lookup::NotText => Err(ConfigError::NotText(name)),
        Lookup::Value(value) if value.is_empty() => Ok(None),
        Lookup::Value(value) => Ok(Some(value)),
    }
}

/// The entries of a list with commas, each checked with `valid`.
fn list(
    get: &impl Fn(&str) -> Lookup,
    name: &'static str,
    valid: impl Fn(&str) -> bool,
    reason: &'static str,
) -> Result<BTreeSet<String>, ConfigError> {
    let text = optional(get, name)?.unwrap_or_default();
    let mut entries = BTreeSet::new();
    for entry in text.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        if !valid(entry) {
            return Err(ConfigError::Invalid(name, reason));
        }
        entries.insert(entry.to_owned());
    }
    Ok(entries)
}

fn is_user_id(text: &str) -> bool {
    UserId::parse(text).is_ok()
}

fn is_room_id(text: &str) -> bool {
    text.starts_with('!') && RoomId::parse(text).is_ok()
}

impl Config {
    /// Reads the configuration from the environment of the process.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| match std::env::var(name) {
            Ok(value) => Lookup::Value(value),
            Err(std::env::VarError::NotPresent) => Lookup::Absent,
            Err(std::env::VarError::NotUnicode(_)) => Lookup::NotText,
        })
    }

    /// Reads the configuration through `get`, which gives the value of a variable name.
    ///
    /// The function does no I/O of its own. `docs/designs/runtime.md` lists the variables and
    /// the rule for each.
    pub fn from_lookup(get: impl Fn(&str) -> Lookup) -> Result<Self, ConfigError> {
        let get = &get;
        let user_id = needed(get, "HERA_USER_ID")?;
        if !is_user_id(&user_id) {
            return Err(ConfigError::Invalid("HERA_USER_ID", "not a Matrix user id"));
        }
        let matrix = MatrixConfig {
            homeserver_url: needed(get, "HERA_HOMESERVER_URL")?,
            user_id,
            device_id: needed(get, "HERA_DEVICE_ID")?,
            access_token: needed(get, "HERA_ACCESS_TOKEN")?,
            store_dir: PathBuf::from(needed(get, "HERA_STORE_DIR")?),
            store_passphrase: needed(get, "HERA_STORE_PASSPHRASE")?,
            recovery_key: optional(get, "HERA_RECOVERY_KEY")?,
        };
        let plugin_token = needed(get, "HERA_PLUGIN_TOKEN")?;
        if !valid_token(plugin_token.as_bytes()) {
            return Err(ConfigError::Invalid(
                "HERA_PLUGIN_TOKEN",
                "it must have 32 to 1024 printable ASCII characters, with no space, quote or backslash",
            ));
        }
        let listen_addr = optional(get, "HERA_LISTEN_ADDR")?
            .unwrap_or_else(|| DEFAULT_LISTEN_ADDR.to_owned())
            .parse()
            .map_err(|_| ConfigError::Invalid("HERA_LISTEN_ADDR", "not a socket address"))?;
        // An empty prefix is a value of its own: each message is then a command.
        let command_prefix = match get("HERA_COMMAND_PREFIX") {
            Lookup::Absent => DEFAULT_COMMAND_PREFIX.to_owned(),
            Lookup::NotText => return Err(ConfigError::NotText("HERA_COMMAND_PREFIX")),
            Lookup::Value(value) => value,
        };
        Ok(Self {
            matrix,
            plugin_token,
            property_db: PathBuf::from(needed(get, "HERA_PROPERTY_DB")?),
            listen_addr,
            admins: list(get, "HERA_ADMINS", is_user_id, "not a Matrix user id")?,
            rooms: list(get, "HERA_ROOMS", is_room_id, "not a room id")?,
            command_prefix,
        })
    }

    /// The texts that the operator must see at the start: the configuration is valid, and the
    /// bot does less or is less safe than the operator can expect.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.rooms.is_empty() {
            warnings.push("HERA_ROOMS is empty: the bot works in no room".to_owned());
        }
        if self.command_prefix.is_empty() {
            warnings
                .push("HERA_COMMAND_PREFIX is empty: each message is read as a command".to_owned());
        }
        if !self.listen_addr.ip().is_loopback() {
            warnings.push(
                "HERA_LISTEN_ADDR is not a loopback address: the plugin protocol has no encryption"
                    .to_owned(),
            );
        }
        warnings
    }

    /// The state that the router starts with. Its map `config` is empty: each plugin can read
    /// that map, so nothing of the configuration goes into it.
    pub fn router_state(&self) -> RouterState {
        RouterState {
            plugin_token: self.plugin_token.clone(),
            command_prefix: self.command_prefix.clone(),
            admins: self.admins.clone(),
            rooms: self.rooms.clone(),
            ..RouterState::default()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const NEEDED: [&str; 8] = [
        "HERA_HOMESERVER_URL",
        "HERA_USER_ID",
        "HERA_DEVICE_ID",
        "HERA_ACCESS_TOKEN",
        "HERA_STORE_DIR",
        "HERA_STORE_PASSPHRASE",
        "HERA_PLUGIN_TOKEN",
        "HERA_PROPERTY_DB",
    ];

    fn needed_only() -> BTreeMap<&'static str, String> {
        BTreeMap::from([
            ("HERA_HOMESERVER_URL", "https://hs.example".to_owned()),
            ("HERA_USER_ID", "@hera:hs.example".to_owned()),
            ("HERA_DEVICE_ID", "DEVICE".to_owned()),
            ("HERA_ACCESS_TOKEN", "access-secret".to_owned()),
            ("HERA_STORE_DIR", "store".to_owned()),
            ("HERA_STORE_PASSPHRASE", "passphrase-secret".to_owned()),
            ("HERA_PLUGIN_TOKEN", TOKEN.to_owned()),
            ("HERA_PROPERTY_DB", "properties.db".to_owned()),
        ])
    }

    fn read(vars: &BTreeMap<&'static str, String>) -> Result<Config, ConfigError> {
        Config::from_lookup(|name| match vars.get(name) {
            Some(value) => Lookup::Value(value.clone()),
            None => Lookup::Absent,
        })
    }

    fn with(name: &'static str, value: &str) -> Result<Config, ConfigError> {
        let mut vars = needed_only();
        vars.insert(name, value.to_owned());
        read(&vars)
    }

    #[test]
    fn a_full_environment_gives_a_configuration() {
        let mut vars = needed_only();
        vars.insert("HERA_RECOVERY_KEY", "recovery-secret".to_owned());
        vars.insert("HERA_LISTEN_ADDR", "10.0.0.1:9000".to_owned());
        vars.insert("HERA_ADMINS", "@a:hs.example".to_owned());
        vars.insert("HERA_ROOMS", "!r:hs.example".to_owned());
        vars.insert("HERA_COMMAND_PREFIX", ".".to_owned());
        let config = read(&vars).unwrap();
        assert_eq!(config.matrix.homeserver_url, "https://hs.example");
        assert_eq!(config.matrix.user_id, "@hera:hs.example");
        assert_eq!(config.matrix.device_id, "DEVICE");
        assert_eq!(config.matrix.access_token, "access-secret");
        assert_eq!(config.matrix.store_dir, PathBuf::from("store"));
        assert_eq!(config.matrix.store_passphrase, "passphrase-secret");
        assert_eq!(
            config.matrix.recovery_key.as_deref(),
            Some("recovery-secret")
        );
        assert_eq!(config.plugin_token, TOKEN);
        assert_eq!(config.property_db, PathBuf::from("properties.db"));
        assert_eq!(config.listen_addr, "10.0.0.1:9000".parse().unwrap());
        assert_eq!(config.admins, BTreeSet::from(["@a:hs.example".to_owned()]));
        assert_eq!(config.rooms, BTreeSet::from(["!r:hs.example".to_owned()]));
        assert_eq!(config.command_prefix, ".");
    }

    #[test]
    fn the_defaults_apply() {
        let config = read(&needed_only()).unwrap();
        assert_eq!(config.listen_addr, "127.0.0.1:7878".parse().unwrap());
        assert_eq!(config.command_prefix, "!");
        assert!(config.admins.is_empty());
        assert!(config.rooms.is_empty());
        assert_eq!(config.matrix.recovery_key, None);
    }

    #[test]
    fn a_needed_variable_that_is_absent_or_empty_is_an_error() {
        for name in NEEDED {
            let mut vars = needed_only();
            vars.remove(name);
            assert_eq!(read(&vars).err(), Some(ConfigError::Missing(name)));
            assert_eq!(with(name, "").err(), Some(ConfigError::Missing(name)));
        }
    }

    #[test]
    fn a_value_that_is_not_text_is_an_error() {
        for name in ["HERA_ACCESS_TOKEN", "HERA_ROOMS", "HERA_COMMAND_PREFIX"] {
            let vars = needed_only();
            let result = Config::from_lookup(|asked| match vars.get(asked) {
                _ if asked == name => Lookup::NotText,
                Some(value) => Lookup::Value(value.clone()),
                None => Lookup::Absent,
            });
            assert_eq!(result.err(), Some(ConfigError::NotText(name)));
        }
    }

    #[test]
    fn a_list_drops_spaces_and_empty_entries() {
        let config = with("HERA_ADMINS", " @a:hs , ,@b:hs,").unwrap();
        assert_eq!(
            config.admins,
            BTreeSet::from(["@a:hs".to_owned(), "@b:hs".to_owned()])
        );
    }

    #[test]
    fn a_bad_id_or_address_is_an_error() {
        let cases = [
            ("HERA_USER_ID", "hera", "not a Matrix user id"),
            ("HERA_ADMINS", "@a:hs,admin", "not a Matrix user id"),
            ("HERA_ROOMS", "!r:hs,#room:hs", "not a room id"),
            ("HERA_ROOMS", "r:hs", "not a room id"),
            ("HERA_LISTEN_ADDR", "localhost", "not a socket address"),
        ];
        for (name, value, reason) in cases {
            assert_eq!(
                with(name, value).err(),
                Some(ConfigError::Invalid(name, reason)),
                "{name}={value}"
            );
        }
    }

    #[test]
    fn the_token_rule() {
        assert!(valid_token(&[b'a'; 32]));
        assert!(valid_token(&[b'~'; 1024]));
        assert!(valid_token(TOKEN.as_bytes()));
        assert!(!valid_token(&[b'a'; 31]));
        assert!(!valid_token(&[b'a'; 1025]));
        for bad in [b' ', b'"', b'\\', b'\n', 0x7f, 0x80, 0x00] {
            let mut token = [b'a'; 40];
            token[7] = bad;
            assert!(!valid_token(&token), "byte {bad}");
        }
        let error = with("HERA_PLUGIN_TOKEN", "short").err().unwrap();
        assert!(matches!(
            error,
            ConfigError::Invalid("HERA_PLUGIN_TOKEN", _)
        ));
    }

    #[test]
    fn an_empty_optional_variable_counts_as_absent() {
        let mut vars = needed_only();
        for name in [
            "HERA_RECOVERY_KEY",
            "HERA_LISTEN_ADDR",
            "HERA_ADMINS",
            "HERA_ROOMS",
        ] {
            vars.insert(name, String::new());
        }
        let config = read(&vars).unwrap();
        assert_eq!(config.matrix.recovery_key, None);
        assert_eq!(config.listen_addr, "127.0.0.1:7878".parse().unwrap());
        assert!(config.admins.is_empty() && config.rooms.is_empty());
    }

    #[test]
    fn an_empty_prefix_stays_empty() {
        assert_eq!(with("HERA_COMMAND_PREFIX", "").unwrap().command_prefix, "");
    }

    #[test]
    fn the_debug_text_and_the_errors_show_no_secret() {
        let mut vars = needed_only();
        vars.insert("HERA_RECOVERY_KEY", "recovery-secret".to_owned());
        let text = format!("{:?}", read(&vars).unwrap());
        for secret in [
            TOKEN,
            "access-secret",
            "passphrase-secret",
            "recovery-secret",
        ] {
            assert!(!text.contains(secret), "{text}");
        }
        let bad_token = "a bad token with spaces, 40 characters..";
        let error = with("HERA_PLUGIN_TOKEN", bad_token).err().unwrap();
        assert!(!format!("{error} {error:?}").contains("bad token"));
    }

    #[test]
    fn an_empty_list_of_rooms_gives_a_warning() {
        assert_eq!(
            read(&needed_only()).unwrap().warnings(),
            vec!["HERA_ROOMS is empty: the bot works in no room".to_owned()]
        );
    }

    #[test]
    fn an_empty_prefix_gives_a_warning() {
        let mut vars = needed_only();
        vars.insert("HERA_ROOMS", "!r:hs".to_owned());
        vars.insert("HERA_COMMAND_PREFIX", String::new());
        assert_eq!(
            read(&vars).unwrap().warnings(),
            vec!["HERA_COMMAND_PREFIX is empty: each message is read as a command".to_owned()]
        );
    }

    #[test]
    fn an_address_that_is_not_loopback_gives_a_warning() {
        let mut vars = needed_only();
        vars.insert("HERA_ROOMS", "!r:hs".to_owned());
        vars.insert("HERA_LISTEN_ADDR", "0.0.0.0:7878".to_owned());
        assert_eq!(
            read(&vars).unwrap().warnings(),
            vec![
                "HERA_LISTEN_ADDR is not a loopback address: the plugin protocol has no encryption"
                    .to_owned()
            ]
        );
    }

    #[test]
    fn a_good_configuration_gives_no_warning() {
        assert!(with("HERA_ROOMS", "!r:hs").unwrap().warnings().is_empty());
    }

    #[test]
    fn the_router_state_has_the_values_and_an_empty_config_map() {
        let mut vars = needed_only();
        vars.insert("HERA_ADMINS", "@a:hs".to_owned());
        vars.insert("HERA_ROOMS", "!r:hs".to_owned());
        let state = read(&vars).unwrap().router_state();
        assert_eq!(state.plugin_token, TOKEN);
        assert_eq!(state.command_prefix, "!");
        assert_eq!(state.admins, BTreeSet::from(["@a:hs".to_owned()]));
        assert_eq!(state.rooms, BTreeSet::from(["!r:hs".to_owned()]));
        assert!(state.config.is_empty() && state.connections.is_empty());
    }
}
