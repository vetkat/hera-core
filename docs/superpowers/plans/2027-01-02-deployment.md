# Deployment: implementation plan

This plan belongs to the design [`deployment.md`](../../designs/deployment.md), which has the
reasons and the decisions. It replaces the text of Task 16 in the
[first plan](2026-06-26-hera-core.md).

## Target files

1. `Dockerfile` (new): the stages `build`, `hera` and `hera-plugin-ping`.
2. `tools/e2e.py` (new): the test with a homeserver. `tools/tests/test_e2e.py` (new): the
   tests of its pure functions.
3. `.github/workflows/e2e.yml` (new): the job `e2e`.
4. `.github/workflows/release.yml`: the job `images`, and `notes` after it.
5. `deploy/` (new): `kustomization.yaml`, `namespace.yaml`, `hera.yaml`, `ping.yaml`,
   `networkpolicy.yaml`, `secret.example.yaml`, `README.md`.
6. `docs/runbooks/e2ee-first-run.md` (new).
7. `renovate.json`: the rule for the Synapse version in `tools/e2e.py`.
8. Documents: `docs/versioning.md` (the images of a release, and the step that makes the
   packages public), `README.md`, `tools/README.md`, `CHANGELOG.md`, `ROADMAP.md` (tick
   T16), and a note under Task 16 of the first plan that links to the design.

## Steps

1. **The pure functions of the test**, test first, in `tools/tests/test_e2e.py`:
   - `encode_frame(obj)` gives the length in decimal digits and then the JSON text.
   - `decode_frame(buffer)` gives the object and the rest, or nothing for a frame that is
     not complete.
   - `registration_mac(secret, nonce, user, password, admin)` gives the HMAC-SHA1 value of
     the registration API of Synapse. The test uses a value that a known-good run gave.
   - `is_reply(event, bot, body, target)` is true only for a text message of the bot with
     that body that is a reply to the target event.
2. **The script**, `tools/e2e.py`, run as `python3 -m tools.e2e <core image> <plugin image>`:
   1. Make a Docker network and a work directory with a random name.
   2. Run the Synapse image in the mode `generate` on the work directory, with the user id
      of the caller. Read the shared secret for registration from the generated
      configuration. Start Synapse with its client port on `127.0.0.1`. Wait for `/health`.
   3. Register the bot and the user with the shared secret. The registration gives a
      session with a device. Log that session of the bot out.
   4. Do the manual login of the bot with a device id.
   5. As the user: make a room with no encryption and invite the bot. As the bot: join.
   6. Start the core container with a named volume at `/data` and the plugin port on
      `127.0.0.1`. Its variables: `HERA_HOMESERVER_URL` with the name of the Synapse
      container on the network, `HERA_USER_ID`, `HERA_DEVICE_ID`, `HERA_ACCESS_TOKEN`,
      `HERA_STORE_PASSPHRASE`, `HERA_PLUGIN_TOKEN` and `HERA_ROOMS` with the room of step 5.
      Wait for the log line `the bot listens for plugins`.
   7. Start the plugin container with `HERA_PLUGIN_TOKEN` and `HERA_CORE_ADDR`. Wait for the
      log line `the plugin has a connection to the core`.
   8. As the user: send `!ping` every 10 seconds until `is_reply` holds for one of them.
      Limit: 60 seconds.
   9. As a plugin with the id `e2e`: the request `hello` with `[token, "e2e", version]`, then
      `property` with `["set", key, value]`. The value is text. Wait for `success: true`.
   10. Stop and remove the core container. Start a new one on the same volume, with the same
       name. Wait for its log line.
   11. As the plugin `e2e`, on a new connection: `property` with `["get", key]`. Compare the
       field `value` of the response.
   12. Send `!ping` every 10 seconds until a `pong` reply to one of them arrives. Limit: 60
       seconds.
   13. Ask the homeserver for the devices of the bot. There must be exactly one, with the
       device id of the login.
   14. Print `PASS`. In each case: on a failure print the logs of the containers, then
       remove the containers, the network, the volumes and the work directory.
3. **See the test fail.** Run it with no image: it must fail with a clear message.
4. **The `Dockerfile`.** Build both targets. Check by a build if the build stage needs
   `cmake`. Run the test: it must print `PASS`. The result of the build: the Rust image has
   each tool that the build needs, so the stage installs nothing.
5. **Wrong versions.** Each of these must make the test fail:
   - a core whose `HERA_PROPERTY_DB` is outside the volume
   - a plugin that answers another text
   - a core that listens on `127.0.0.1`, which is the default with no variable of the image
6. **The workflows.** `e2e.yml` and the job `images` of `release.yml`. The job `images`
   checks the repository out with `fetch-depth: 0`, as `notes` does, for the check that the
   commit is on `main`.
7. **The manifests.** `kubectl kustomize deploy/` must render. That is the only check of
   the manifests.
8. **The runbook**, `renovate.json` and the documents of target 8.

## Checks before the pull request

`python3 -m tools.tests`, the test with a homeserver, `kubectl kustomize deploy/`, the Rust
checks of the definition of done, markdownlint, `python3 -m tools.text_check`, and a scan of
the diff for private names and addresses.
