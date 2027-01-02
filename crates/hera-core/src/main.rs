//! The binary `hera`: it reads the configuration from the environment, builds the real parts
//! and runs the loop. `docs/designs/runtime.md` lists the variables and the exit codes.

// The futures of `matrix-sdk` are deep types. See the same line in `lib.rs`.
#![recursion_limit = "256"]

use hera_core::config::Config;
use hera_core::matrix::MatrixClient;
use hera_core::runtime::{run, Effects};
use hera_core::socket::SocketServer;
use hera_core::store::SqliteStore;
use std::process::ExitCode;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::mpsc;

/// The most inputs that wait for the loop. When it is full, the socket and the sync wait.
const INPUT_QUEUE: usize = 1024;
/// The exit code for a configuration that is not valid. A new start does not help.
const EXIT_CONFIG: u8 = 2;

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
    for warning in config.warnings() {
        tracing::warn!("{warning}");
    }
    match serve(&config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("the bot stops: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Builds the real parts and runs them until a signal comes or one of them ends.
///
/// Returns `Ok` for SIGINT and SIGTERM, and an error in each other case.
async fn serve(config: &Config) -> anyhow::Result<()> {
    // The handlers come first: a stop signal while the client connects must not be lost.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let store = Arc::new(SqliteStore::open(&config.property_db)?);
    let matrix = Arc::new(MatrixClient::connect(&config.matrix).await?);
    let listener = TcpListener::bind(config.listen_addr).await?;

    let (inputs, inbound) = mpsc::channel(INPUT_QUEUE);
    let server = SocketServer::new(inputs.clone());
    let effects = Effects {
        socket: Arc::new(server.writers()),
        matrix: matrix.clone(),
        store,
    };
    tracing::info!(address = %config.listen_addr, "the bot listens for plugins");

    tokio::select! {
        () = run(config.router_state(), inbound, effects) => {
            anyhow::bail!("the loop ended")
        }
        result = matrix.run_sync(inputs) => {
            result?;
            anyhow::bail!("the Matrix sync ended")
        }
        () = server.run(listener) => anyhow::bail!("the socket server ended"),
        _ = interrupt.recv() => {
            tracing::info!("SIGINT: the bot stops");
            Ok(())
        }
        _ = terminate.recv() => {
            tracing::info!("SIGTERM: the bot stops");
            Ok(())
        }
    }
}
