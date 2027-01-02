# hera-plugin-ping

The reference plugin of Hera. A user writes `!ping` in a room of the bot, and the plugin
answers `pong` as a reply to that message. The plugin is also the example for a new plugin:
copy the crate and change `answer`. The design is
[`docs/designs/ping-plugin.md`](../../docs/designs/ping-plugin.md).

## How to run it

The core must run first. Then:

```bash
HERA_PLUGIN_TOKEN=<the plugin token of the core> cargo run -p hera-plugin-ping
```

| Variable | Needed | Meaning |
| --- | --- | --- |
| `HERA_PLUGIN_TOKEN` | yes | The plugin token of the core. The core has the variable of the same name. |
| `HERA_CORE_ADDR` | no | The address of the plugin socket of the core: a host and a port. The default is `127.0.0.1:7878`. |
| `RUST_LOG` | no | The log level. The default is `info`. |

| Exit code | Meaning |
| --- | --- |
| 0 | SIGINT or SIGTERM stopped the plugin. |
| 1 | The first connection failed, or the core refused the registration of the command. |
| 2 | The configuration is not valid. |

Run the plugin under a supervisor, such as systemd or Kubernetes, that starts it again after
it exits. The plugin exits with code 1 when it starts before the core. It also exits with
code 1 when the core refuses the hello. The causes of a refusal are a wrong token, an older
copy of the plugin that still holds the id `ping`, and a core with 64 connections.

After the first connection, the plugin does not exit when the connection ends. It tries again
with a wait that grows from 1 second to 60 seconds, and it registers its command again.

## Interface

- `answer(&PluginEvent) -> Option<Reply>`: the logic. It is pure.
- `serve(&mut Plugin<S>)`: registers `ping` and answers each event on one connection. It
  returns only with an error.
- `Config::from_env()` and `Config::from_lookup(get)`: the configuration. The `Debug` text
  hides the token.

## Files

- `src/lib.rs`: `answer`, `serve` and their tests. The tests of `serve` use a scripted core
  over a stream in memory.
- `src/config.rs`: `Config`, `ConfigError` and `Lookup`.
- `src/main.rs`: the binary. It reads the environment, connects, connects again and stops on a
  signal. No test runs it.

## What to know

- The plugin does not subscribe to `COMMAND`. The core sends a command to the plugin that
  registered it.
- When the core answers a reply with a failure, such as `busy`, the plugin logs a warning and
  drops the reply. A plugin whose reply matters must keep it and send it again.
- The test of the full loop is in `hera-core`, in `src/ping_tests.rs`, because it needs the
  accept loop of the socket server.
- No test runs the plugin against the binary `hera` or a real homeserver. T16 adds that.
