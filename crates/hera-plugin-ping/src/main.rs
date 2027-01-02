//! The binary of the reference plugin. It reads the configuration from the environment,
//! connects to the core and answers the command `ping`. `docs/designs/ping-plugin.md` lists
//! the variables and the exit codes.

use hera_plugin_ping::{serve, Config};
use hera_rs::{Connector, Error, Hello};
use std::convert::Infallible;
use std::process::ExitCode;
use std::time::Duration;
use tokio::signal::unix::{signal, SignalKind};

/// The plugin id. The core keeps the properties of a plugin under this id.
const PLUGIN_ID: &str = "ping";
/// The exit code for a configuration that is not valid. A new start does not help.
const EXIT_CONFIG: u8 = 2;
/// The time limit for the first connection and its hello.
const FIRST_CONNECT_LIMIT: Duration = Duration::from_secs(15);

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            tracing::error!("the configuration is not valid: {error}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let signals = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
    );
    let (mut interrupt, mut terminate) = match signals {
        (Ok(interrupt), Ok(terminate)) => (interrupt, terminate),
        (Err(error), _) | (_, Err(error)) => {
            tracing::error!("the plugin cannot wait for signals: {error}");
            return ExitCode::FAILURE;
        }
    };
    // A signal drops the work, and with it the client. That closes the connection.
    tokio::select! {
        result = work(&config) => match result {
            Err(error) => {
                tracing::error!("the plugin stops: {error}");
                ExitCode::FAILURE
            }
            Ok(never) => match never {},
        },
        _ = interrupt.recv() => {
            tracing::info!("SIGINT: the plugin stops");
            ExitCode::SUCCESS
        }
        _ = terminate.recv() => {
            tracing::info!("SIGTERM: the plugin stops");
            ExitCode::SUCCESS
        }
    }
}

/// Connects to the core and serves, and connects again each time the connection ends.
///
/// Returns when the first connection fails, or when the core refuses the registration. The
/// first try has no retry on purpose: a wrong token must stop the plugin at once, and a
/// [`Connector`] tries for ever.
async fn work(config: &Config) -> Result<Infallible, Error> {
    let hello = Hello::new(&config.token, PLUGIN_ID, env!("CARGO_PKG_VERSION"));
    let first = hera_rs::connect(&config.core_addr, &hello);
    let mut plugin = match tokio::time::timeout(FIRST_CONNECT_LIMIT, first).await {
        Ok(result) => result?,
        Err(_) => return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
    };
    tracing::info!(address = %config.core_addr, "the plugin has a connection to the core");
    let mut connector = Connector::new(&config.core_addr, hello);
    loop {
        let error = match serve(&mut plugin).await {
            Err(error) => error,
            Ok(never) => match never {},
        };
        if !error.is_fatal() {
            return Err(error);
        }
        tracing::warn!(%error, "the connection to the core ended");
        plugin = connector.reconnect(plugin).await;
        tracing::info!("the plugin has a new connection to the core");
    }
}
