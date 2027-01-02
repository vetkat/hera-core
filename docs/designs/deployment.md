# Deployment: the images, the example manifests, the runbook and the test with a homeserver

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

This design is task T16 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md),
the last task of release 0.1.0. After T14 the bot works in tests with a fake homeserver. No
person and no job ran the binary `hera` against a real homeserver yet. Nobody can install
the bot, because the project has no container image.

T16 adds four parts:

1. A `Dockerfile` that builds one image for the core and one for the ping plugin, and a job
   that pushes both to `ghcr.io` for each release.
2. A test that starts a throwaway homeserver in a container and runs both images against it.
3. Example manifests for Kubernetes in `deploy/`.
4. A runbook for the first start, which is also the acceptance procedure of release 0.1.0.

### Terms

* **Core**: the daemon `hera`. **Ping plugin**: the binary `hera-plugin-ping`.
* **Homeserver**: the Matrix server of the account of the bot.
* **Throwaway homeserver**: a Synapse container that the test starts with an empty database
  and removes at its end. Synapse is the reference homeserver of Matrix.
* **Operator**: the person who installs and runs the bot.
* **Deploy target**: the real cluster of the maintainer, with its names, its addresses and
  its secrets.
* **Plugin port**: the TCP port 7878 of the core, where plugins connect. The core serves at
  most 64 connections. A connection that sends no hello within 10 seconds ends.
* **Cross-signing** and **recovery key**: the Matrix way to mark a device as verified. The
  recovery key opens the stored keys of the account for a new device.
* **`all-checks`**: the CI job that the branch protection of `dev` and `main` requires.
* **Manual login**: one `POST /_matrix/client/v3/login` request by the operator. It gives the
  access token and the device id that the core uses. The
  [design of the Matrix transport](matrix-transport.md) has the reason.

## The Problem

The plan for T16 is from the time before the move to GitHub. It names a private registry, a
workflow of another forge, an encrypted secret file and the network product of one cluster.
Four things changed:

1. The repository is public. The deploy target must stay out of it. So the manifests here
   can only be an example, and the encrypted secret of the plan cannot be here.
2. The maintainer decided on 2027-01-02: the registry is `ghcr.io`. The liveness check is
   that the process answers on the plugin port. The bot gets no exception from the rate
   limit. T16 adds a CI job with a throwaway homeserver that runs the binary `hera`.
3. `renovate.json` exists already.
4. The notes of T9, T10 and T11 under Task 16 of the plan add duties for the runbook and the
   manifests.

## Goals

* A tag `v<version>` on `main` gives two images on `ghcr.io` with that version.
* A job shows on each pull request that the images work with a real homeserver: `!ping` in a
  room gives `pong`.
* The same job shows that a property of a plugin is still there after a new start of the
  core. That is the note of T9: no other automated test uses a real database file.
* An operator with a Kubernetes cluster can start from the example manifests.
* The runbook takes an operator from an empty account to a bot that answers in an encrypted
  room, and it lists the manual acceptance test.
* No secret, and no name or address of the deploy target, is in the repository.

## Non-Goals

* **The manifests of the deploy target.** They are in a private repository of the maintainer.
* **A test with end-to-end encryption in CI.** The test client of the job is a script with
  plain HTTP requests. It cannot encrypt. The runbook has the manual test in an encrypted
  room.
* **A liveness check of the Matrix sync.** The maintainer decided that it is not part of this
  task.
* **A Helm chart.**
* **Images for more platforms.** The images are for `linux/amd64`.

## Open Questions

None.

## Critical User Journeys (CUJs)

### CUJ 1: The maintainer makes a release

Vetkat pushes the tag `v0.1.0` on `main`. The release workflow runs the checks and makes the
GitHub release, as today. A new job then builds the two images and pushes them as
`ghcr.io/vetkat/hera-core/hera:0.1.0` and `ghcr.io/vetkat/hera-core/hera-plugin-ping:0.1.0`.

### CUJ 2: A contributor breaks the start of the bot

Priya changes the code that reads the configuration. The unit tests pass. The job `e2e` fails:
the core container exits, and the job prints its log. Priya sees the error before the merge.

### CUJ 3: An operator installs the bot

Sam copies `deploy/` into a private repository. Sam follows the runbook: the manual login,
the secret, the rooms, cross-signing. Sam applies the manifests. The log of the core shows
the joined rooms. Sam writes `!ping` in an encrypted room and gets `pong`.

### CUJ 4: An operator checks a new version

Sam raises the image version in the private repository. After the new start, Sam runs the
manual acceptance test of the runbook.

## Technical Plan (Architecture)

### The images

One `Dockerfile` at the root of the repository, with three stages:

1. **`build`**, from the official Rust image of the Rust version in `rust-toolchain.toml`. The
   TLS library of `matrix-sdk` builds C code, and that image has the compiler for it. The
   stage runs `cargo build --release --locked` for the two binaries.
2. **`hera`**, from the `cc` variant of the distroless image, of the same Debian release as
   the build image. That variant has glibc, `libgcc` and the CA certificates. SQLite is part
   of the binary. The stage holds the binary `hera` and an empty directory `/data` that
   belongs to the user of the image.
3. **`hera-plugin-ping`**, from the same base, with the binary of the plugin.

`docker build --target hera` gives the image of the core, and
`docker build --target hera-plugin-ping` the other. The first stage is the same for both, so
the second build uses the cache of the first.

The names are `ghcr.io/vetkat/hera-core/hera` and `ghcr.io/vetkat/hera-core/hera-plugin-ping`:
the registry, the owner, the repository and the binary. Each image has the label
`org.opencontainers.image.source` with the URL of the repository.

Both images run as the user 65532, which is not root. The image of the core sets three
variables: `HERA_LISTEN_ADDR=0.0.0.0:7878`, `HERA_STORE_DIR=/data/store` and
`HERA_PROPERTY_DB=/data/properties.db`. The operator mounts a volume at `/data`.

A new named
volume of Docker takes the owner of `/data` in the image. In Kubernetes, `fsGroup` makes the
volume writable. The core logs a warning at each start for the address `0.0.0.0`. In a
container that address is correct, because the network decides who reaches the port.

The `Dockerfile` pins both base images with a tag and a digest. The distroless image has the
tag `nonroot` and no version tags, so its digest is the pin. Renovate raises both.
`.dockerignore` exists already.

### The release job

`.github/workflows/release.yml` gets a job `images` between the jobs `checks` and `notes`.
The job `notes` makes the GitHub release, so a release exists only when the images exist.
The steps of `images`:

1. Check the repository out.
2. For a tag push: fail unless the commit is on `main`. Then check the version against the
   tag with `tools/check-version.sh`. These are the two checks that the job `notes` has
   today. They come first here, so a wrong tag pushes no image. The job `notes` keeps them.
3. Build both targets.
4. Run the test with a homeserver on the two images.
5. For a tag push only (`github.event_name == 'push'`): log in to `ghcr.io` with the token of
   the workflow. Push each image with the version of the tag, with no `v`.

The job has the permissions `contents: read` and `packages: write`. It uses `docker` of the
runner and no action of a third party. It pushes no tag `latest`. An operator pins a
version, and Renovate raises it.

A manual run of the workflow is a dry run, as today: it builds and tests, and pushes
nothing.

A new package on `ghcr.io` is private at first. After the first release, the maintainer sets
both packages to public, once, in the package settings. `docs/versioning.md` gets that step.

### The test with a homeserver

The test is a Python module, `tools/e2e.py`. It uses only the standard library and the
`docker` command. It takes the names of the two images as arguments. A new workflow
`.github/workflows/e2e.yml` builds both images from the `Dockerfile` and runs the module. So
the job also tests the `Dockerfile`.

The test proves four things with a real homeserver, real images and real files:

1. The core starts from a manual login and answers `!ping` in a room with `pong`, as a reply
   to that message.
2. A property that a plugin sets is still there after a new start of the core on the same
   volume.
3. After that new start, the ping plugin connects again and answers `!ping` again.
4. The core keeps one device. After the new start, the account of the bot has exactly one
   device.

How it works, in short. The [plan](../superpowers/plans/2027-01-02-deployment.md) has the
steps.

* The test makes a Docker network, a Synapse container with an empty database and two
  accounts: the bot and a user. The `generate` mode of the Synapse image writes the
  configuration, the signing key and a shared secret for registration. The registration
  makes a device, so the test logs that session of the bot out before the manual login.
* The test does the manual login of the bot. As the user, it makes a room with no encryption
  and invites the bot. With the access token of the bot, it joins the room. The core never
  joins a room by itself.
* The core binds the plugin port only after it connected to the homeserver, and the ping
  plugin exits when its first connection fails. So the test waits for the log line
  `the bot listens for plugins` of the core before it starts the plugin. It waits for the
  line `the plugin has a connection to the core` before it sends `!ping`. The plugin writes
  that line before it registers its command.
* For the property, the test speaks the plugin protocol itself, as a plugin with the id
  `e2e`. A frame is the length in decimal digits and then the JSON text, so the codec is a
  few lines. The test publishes the plugin port on `127.0.0.1` of the runner only.
* So the first `!ping` can come before the command exists. After the new start, the plugin
  may still wait to connect. In both places the test sends `!ping` every 10 seconds, up to
  60 seconds, until a `pong` arrives as a reply to one of them. It repeats no other request.
* The homeserver has the default rate limits of Synapse. The test sends at most 12
  messages in 2 minutes, which is under the default limit.
* Each wait has a time limit. At the end, in each case, the test removes the containers, the
  network and the volumes. On a failure it first prints the logs of the three containers.

The pure parts of the module are functions with tests in `tools/tests/test_e2e.py`. They are
the frame codec, the signature of the registration request, and the check that a room event
is the wanted reply. The job `e2e` runs `python3 -m tools.tests` before it builds the images.
No other job runs the tool tests today.

The workflow runs for each pull request and for each push to `dev` and `main`. It is not
part of `all-checks`, because it can fail for a reason outside the code, such as a failed
image pull. The maintainer decides after the first weeks of runs if the branch protection
requires it. Until then, the author of a pull request treats a red `e2e` as a failure.

`tools/e2e.py` pins the Synapse image by version, in one constant. The job `e2e` and the
release job both use it. A rule in `renovate.json` raises it.

### The example manifests

`deploy/` holds an example for Kubernetes, with Kustomize. It has no name of a cluster, a
node or a storage class.

| File | Content |
| --- | --- |
| `kustomization.yaml` | The list of the files, the namespace `hera` and the two image versions. Kustomize keeps the versions in one place, where Renovate finds them. |
| `namespace.yaml` | The namespace. |
| `hera.yaml` | The Deployment of the core, with one replica and the strategy `Recreate`. Two copies of the core must never share the account or the database files. Also the Service on port 7878 and the PersistentVolumeClaim for `/data`. |
| `ping.yaml` | The Deployment of the ping plugin, with the label `hera.plugin: "true"`, `HERA_CORE_ADDR=hera:7878` and the security context of the core. It reads only the key `HERA_PLUGIN_TOKEN` of the Secret, with `secretKeyRef`. So the plugin never gets the access token, the passphrase or the recovery key. |
| `networkpolicy.yaml` | A NetworkPolicy of plain Kubernetes for the pods with the label `app: hera`, with the policy type `Ingress` only: only pods with the label `hera.plugin: "true"` reach port 7878 of the core. It does not limit egress. |
| `secret.example.yaml` | A Secret with placeholder values and a comment for each key. The kustomization does not list it. |
| `README.md` | What to change, and what the example does not decide. |

The Deployment of the core:

* reads the secrets from the Secret `hera` with `envFrom`. The other variables, such as
  `HERA_HOMESERVER_URL`, `HERA_USER_ID`, `HERA_ROOMS` and `HERA_ADMINS`, are plain values in
  the Deployment
* has a startup probe and a liveness probe of the kind `tcpSocket` on port 7878, and no
  readiness probe. Plugins connect to the core, and the Service has no other client, so a
  readiness probe adds nothing. The core opens the port only after it connected to the
  homeserver. So the startup probe allows 5 minutes: a period of 10 seconds and 30 failures.
  The liveness probe has a period of 30 seconds
* runs as the user 65532 with `runAsNonRoot`, `fsGroup: 65532`, no privilege escalation, no
  capabilities and the default seccomp profile. The root file system is read-only. `/data`
  is the volume, and `/tmp` is an `emptyDir` for the temporary files of SQLite

Each probe gives two log lines at the level `info` in the core. A probe still passes when
all 64 connection places are full, because the core accepts the connection and then drops
it.

The ping plugin exits when the core does not listen yet, so its pod starts again until the
core is up. The README says that this is normal.

The NetworkPolicy carries weight. A peer with no token can hold all 64 connection places and
so keep plugins out ([protocol hardening](protocol-hardening.md)). The kubelet probes from
the node. Most network plugins let that traffic pass a NetworkPolicy, but the README tells
the operator to check it for their plugin. The README says that the cluster
needs a network plugin that enforces NetworkPolicy.

It also says that the example does not
limit egress. An operator who limits it must allow DNS and the homeserver.

The README lists what the operator decides: the storage class, the secret tool, the node
choice and the egress rules.

CI renders the example: the job `e2e` runs `kubectl kustomize deploy/`. That finds a wrong
kustomization. It does not check the fields of each object against the API of Kubernetes.

### The runbook

`docs/runbooks/e2ee-first-run.md`, in numbered steps:

1. **The account.** Make the account of the bot on the homeserver.
2. **The manual login.** One `curl` command for `POST /_matrix/client/v3/login` with the
   password, a device id and the device name `hera`. The answer has the access token. The
   password goes into no file of the bot.
3. **The secret.** The keys of the Secret: the access token, the device id, the store
   passphrase, the plugin token and, after step 5, the recovery key. How to make a token of
   32 or more characters. The values that are no secret go into the Deployment: the URL of
   the homeserver, the user id, the rooms and the admins.
4. **The rooms.** Log in as the bot with another Matrix client. Join the rooms. Put the room
   ids in `HERA_ROOMS`.
5. **Cross-signing.** In that client, set cross-signing and the recovery key up. Put the
   recovery key in the Secret. Log that client out. After the first start that shows the
   device as verified, the operator can remove the recovery key from the Secret.
6. **The start.** Apply the manifests. The log must show the joined rooms.
7. **The acceptance test**, a list with a box for each line. It is the list of the plan:
   * `!ping` in an encrypted room gives `pong`.
   * Two new starts: the account has the device of the configuration and no other, the
     device still shows as verified, and the log of the second start has no error about the
     recovery key.
   * A command during a short new start gets its answer.
   * Stop the bot for three minutes, send a command, start the bot: no answer.
   * Cut the network for five minutes: the plugins get `DISCONNECT` and `CONNECT`, once each.
   * A property is still there after a new start. The operator has no tool for this step.
     The job `e2e` does it on each pull request and before each release, so the runbook
     only names it.
8. **What to know.** The age rule: the bot ignores an event whose time stamp differs more
   than 120 seconds from its clock. So the clock of the machine must be right, and a command
   that a user sends while the bot is down for longer gets no answer. The rate limit: the
   homeserver limits the bot as each other user, and the core keeps up to 64 sends in its
   queue. The plugin port: only plugins must reach it.

The runbook uses `hs.example` and placeholder names only.

### Renovate

`renovate.json` gets one rule for the Synapse version in `tools/e2e.py`. Renovate
finds the base images of the `Dockerfile` and the images in `deploy/` with its standard
rules.

### Changes to CI

This task changes `.github/workflows/release.yml` and adds `.github/workflows/e2e.yml`. The
maintainer asked for both. The issue of T16 lists the job that builds and pushes the image.
The decision of 2027-01-02 asks for the job with the throwaway homeserver. The pull
request says so.

## Alternatives Considered

### Alternative A: The test runs the binaries of a debug build, with no image

* **Pros**: Faster. A debug build takes about half the time of a release build.
* **Cons**: The `Dockerfile` gets its first run at the release tag. A failure there costs a
  new version.
* **Reason for Rejection**: The image is the thing that an operator runs, so the test runs
  the image.

### Alternative B: The real manifests with an encrypted secret, as in the plan

* **Pros**: One repository.
* **Cons**: It puts the names of the deploy target in a public repository.
* **Reason for Rejection**: The maintainer decided that the deploy target stays out.

### Alternative C: A smaller homeserver for the test, such as Conduit

* **Pros**: It starts faster.
* **Cons**: Most homeservers run Synapse, and a smaller server differs in details.
* **Reason for Rejection**: The test must match what operators run.

### Alternative D: The test in Rust, as an ignored `cargo test`

* **Pros**: One language.
* **Cons**: It needs an HTTP client as a dependency for tests, and `cargo test` would start
  containers.
* **Reason for Rejection**: The test drives containers from outside, and a script does that
  with no new dependency.

### Alternative E: Docker actions of a third party for the build and the push

* **Pros**: A layer cache between runs.
* **Cons**: Four more actions to pin and to trust in a job that has `packages: write`.
* **Reason for Rejection**: A release is rare, and the plain `docker` command is enough. The
  job `e2e` can get a cache later if its time hurts.

### Alternative F: The property check stays a manual step of the runbook

* **Pros**: No codec for the plugin protocol in the test. The note of T9 asked for a manual
  step only.
* **Cons**: Then no automated test ever uses a real database file.
* **Reason for Rejection**: The codec is a few lines, and the check runs on each pull
  request. A small Rust program on `hera-rs` was the other way. It needs a third image that
  exists only for the test.

## Risks & Mitigations

* **Risk:** the job `e2e` is slow, because it makes a release build. **Mitigation:** it is
  not part of `all-checks`, so it does not hold the other checks. The pull request reports
  the time of the first runs.
* **Risk:** the job fails for a reason outside the code, such as a failed image pull.
  **Mitigation:** the job prints the logs of the containers, and a person can run it again.
  That is one reason why it starts outside the branch protection.
* **Risk:** the test has no encryption, so a fault in the crypto store stays hidden.
  **Mitigation:** the acceptance test of the runbook.
* **Risk:** an operator applies the example as it is, with the placeholder secret.
  **Mitigation:** the kustomization does not list the example secret, so the pods do not
  start without a real one.
* **Risk:** the probe lines fill the log. **Mitigation:** two lines at `info` for each
  probe, with a period of 30 seconds. The README names it.
* **Risk:** a secret of the test gets into a log. **Mitigation:** each secret of the test is
  a random value for one run on a throwaway server.

## Future Improvements

* A liveness check that knows the state of the Matrix sync.
* A cache for the image build of the job `e2e`.
* Images for `linux/arm64`.

## Detailed Implementation Plan

The plan is in
[`docs/superpowers/plans/2027-01-02-deployment.md`](../superpowers/plans/2027-01-02-deployment.md).
