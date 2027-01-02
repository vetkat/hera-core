//! The configuration of the plugin, from environment variables.

use std::fmt;

/// The default address of the plugin socket of the core. It is the default listen address of
/// the core.
const DEFAULT_CORE_ADDR: &str = "127.0.0.1:7878";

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
    /// A variable that the plugin needs is not set, or is empty.
    #[error("{0} is not set")]
    Missing(&'static str),
    /// The value of a variable is not valid UTF-8.
    #[error("{0} is not valid UTF-8 text")]
    NotText(&'static str),
}

/// The configuration of the plugin. The `Debug` text hides the token.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// The plugin token of the core, from `HERA_PLUGIN_TOKEN`.
    pub token: String,
    /// The address of the plugin socket of the core, from `HERA_CORE_ADDR`. It is a host and a
    /// port as text, so a host name works.
    pub core_addr: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("core_addr", &self.core_addr)
            .finish_non_exhaustive()
    }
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

impl Config {
    /// Reads the configuration from the environment of the process.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| match std::env::var(name) {
            Ok(value) => Lookup::Value(value),
            Err(std::env::VarError::NotPresent) => Lookup::Absent,
            Err(std::env::VarError::NotUnicode(_)) => Lookup::NotText,
        })
    }

    /// Reads the configuration through `get`, which gives the value of a variable name. The
    /// function does no I/O of its own.
    ///
    /// `HERA_PLUGIN_TOKEN` must have a value. The plugin does not check its form: the core has
    /// that rule. `HERA_CORE_ADDR` has the default `127.0.0.1:7878`.
    pub fn from_lookup(get: impl Fn(&str) -> Lookup) -> Result<Self, ConfigError> {
        let get = &get;
        let token =
            optional(get, "HERA_PLUGIN_TOKEN")?.ok_or(ConfigError::Missing("HERA_PLUGIN_TOKEN"))?;
        let core_addr =
            optional(get, "HERA_CORE_ADDR")?.unwrap_or_else(|| DEFAULT_CORE_ADDR.to_owned());
        Ok(Self { token, core_addr })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const TOKEN: &str = "a-token-of-the-tests-0123456789abcdef";

    fn read(vars: &[(&'static str, Lookup)]) -> Result<Config, ConfigError> {
        let vars: BTreeMap<_, _> = vars.iter().cloned().collect();
        Config::from_lookup(|name| vars.get(name).cloned().unwrap_or(Lookup::Absent))
    }

    fn value(text: &str) -> Lookup {
        Lookup::Value(text.to_owned())
    }

    #[test]
    fn a_token_alone_gives_the_default_address() {
        let config = read(&[("HERA_PLUGIN_TOKEN", value(TOKEN))]).unwrap();
        assert_eq!(config.token, TOKEN);
        assert_eq!(config.core_addr, "127.0.0.1:7878");
    }

    #[test]
    fn an_address_is_taken_as_text() {
        let config = read(&[
            ("HERA_PLUGIN_TOKEN", value(TOKEN)),
            ("HERA_CORE_ADDR", value("hera-core:7878")),
        ])
        .unwrap();
        assert_eq!(config.core_addr, "hera-core:7878");
    }

    #[test]
    fn an_empty_address_gives_the_default_address() {
        let config = read(&[
            ("HERA_PLUGIN_TOKEN", value(TOKEN)),
            ("HERA_CORE_ADDR", value("")),
        ])
        .unwrap();
        assert_eq!(config.core_addr, "127.0.0.1:7878");
    }

    #[test]
    fn a_token_that_is_absent_or_empty_is_an_error() {
        assert_eq!(
            read(&[]).unwrap_err(),
            ConfigError::Missing("HERA_PLUGIN_TOKEN")
        );
        assert_eq!(
            read(&[("HERA_PLUGIN_TOKEN", value(""))]).unwrap_err(),
            ConfigError::Missing("HERA_PLUGIN_TOKEN")
        );
    }

    #[test]
    fn a_value_that_is_not_text_is_an_error() {
        assert_eq!(
            read(&[("HERA_PLUGIN_TOKEN", Lookup::NotText)]).unwrap_err(),
            ConfigError::NotText("HERA_PLUGIN_TOKEN")
        );
        assert_eq!(
            read(&[
                ("HERA_PLUGIN_TOKEN", value(TOKEN)),
                ("HERA_CORE_ADDR", Lookup::NotText)
            ])
            .unwrap_err(),
            ConfigError::NotText("HERA_CORE_ADDR")
        );
    }

    #[test]
    fn the_debug_text_and_the_errors_show_no_token() {
        let config = read(&[("HERA_PLUGIN_TOKEN", value(TOKEN))]).unwrap();
        let text = format!("{config:?}");
        assert!(!text.contains(TOKEN), "{text}");
        assert!(text.contains("127.0.0.1:7878"), "{text}");
    }
}
