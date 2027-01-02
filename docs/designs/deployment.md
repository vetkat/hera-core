# Deployment: the images, the example manifests, the runbook and the test with a homeserver

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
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

1. **`build`**, from the official Rust image of the pinned Rust version. It installs `cmake`,
   because the TLS library of `matrix-sdk` builds C code. It runs
   `cargo build --release --locked` for the two binaries.
2. **`hera`**, from a distroless image with glibc and the CA certificates. It holds the binary
   `hera` and runs as a user that is not root.
3. **`hera-plugin-ping`**, from the same base, with the binary of the plugin.

`docker build --target hera` gives the image of the core, and
`docker build --target hera-plugin-ping` the other. The first stage is the same for both, so
the second build uses the cache of the first.

The image of the core sets three variables: `HERA_LISTEN_ADDR=0.0.0.0:7878`,
`HERA_STORE_DIR=/data/store` and `HERA_PROPERTY_DB=/data/properties.db`. The operator mounts
a volume at `/data`. The user of the image has the id 65532, so the volume must be writable
for that id. A `.dockerignore` keeps `target/` and `.git/` out of the build context.

The `Dockerfile` pins both base images with a version and a digest. Renovate raises them.

### The release job

`.github/workflows/release.yml` gets a job `images`. It needs the job `notes`, and it runs
only for a tag. Its steps:

1. Check the repository out.
2. Log in to `ghcr.io` with the token of the workflow. The job has `packages: write`.
3. Build both targets.
4. Push each image with the version of the tag, with no `v`.

The job pushes no tag `latest`. An operator pins a version, and Renovate raises it.

The job uses `docker` of the runner and no action of a third party.

### The test with a homeserver

A Python script, `tools/e2e/run.py`, is the test. It uses only the standard library and the
`docker` command. It takes the names of the two images as arguments. A new workflow
`.github/workflows/e2e.yml` builds both images from the `Dockerfile` and runs the script. So
the job also tests the `Dockerfile`.

The script:

1. Makes a Docker network and a work directory, both with a random name.
2. Writes a Synapse configuration: a SQLite database, no federation, and a shared secret for
   registration. It starts the Synapse container and waits until `/health` answers.
3. Registers two accounts through the registration API with the shared secret: the bot and a
   user.
4. Does the manual login of the bot: a login request with a device id. That gives the access
   token.
5. As the user: makes a room with no encryption and invites the bot. As the bot, with the
   same access token: joins the room. The core never joins a room by itself.
6. Starts the core container with its variables and a volume for `/data`. Starts the plugin
   container with the plugin token and the address of the core.
7. As the user: sends `!ping`. Reads the messages of the room until a message of the bot
   arrives that has the body `pong` and is a reply to that event. The limit is 60 seconds.
8. Speaks the plugin protocol itself on the published plugin port, as a plugin with the id
   `e2e`: a hello, then a `property` request that sets a value.
9. Stops the core container and starts a new one on the same volume. The new core uses the
   same access token and device id.
10. Reads the property back over a new connection, and checks the value.
11. Sends `!ping` again and waits for `pong`. This shows that the ping plugin connected
    again and registered its command again.
12. Prints `PASS`. In each case, at the end, it removes the containers, the network and the
    work directory. On a failure it first prints the logs of the three containers.

The script has a time limit for each wait and exits with a code that is not zero on a
failure. After a new start of the core, the plugin may still wait to connect. So in step 11 the
script repeats `!ping` every 5 seconds up to the limit. It repeats no other command.

The pure parts of the script are functions with unit tests:

* the frame of the plugin protocol: encode, and decode from a buffer
* the Synapse configuration text
* the signature of the registration request
* the check that a room event is the wanted reply

The tests are in `tools/e2e/test_run.py` and run with the other tool tests.

The workflow runs for each pull request and for each push to `dev` and `main`. It is not
part of `all-checks`. The maintainer decides if the branch protection requires it. Until
then, the author of a pull request treats a red `e2e` as a failure.

The job pins the Synapse image by version. A rule in `renovate.json` raises it.

### The example manifests

`deploy/` holds an example for Kubernetes, with Kustomize. It has no name of a cluster, a
node or a storage class.

| File | Content |
| --- | --- |
| `kustomization.yaml` | The list of the files, the namespace `hera` and the two image versions. |
| `namespace.yaml` | The namespace. |
| `hera.yaml` | The Deployment of the core, with one replica and the strategy `Recreate`. Two copies of the core must never share the account or the database files. Also the Service on port 7878 and the PersistentVolumeClaim for `/data`. |
| `ping.yaml` | The Deployment of the ping plugin, with the label `hera.plugin: "true"`. |
| `networkpolicy.yaml` | A NetworkPolicy of plain Kubernetes: only pods with the label `hera.plugin: "true"` reach port 7878 of the core. |
| `secret.example.yaml` | A Secret with placeholder values and a comment for each key. The kustomization does not list it. |
| `README.md` | What to change, and what the example does not decide. |

The Deployment of the core:

* reads the secrets from the Secret `hera` with `envFrom`, and the other variables as plain
  values
* has a liveness probe and a readiness probe of the kind `tcpSocket` on port 7878. Each
  probe gives two log lines at the level `info` in the core, and holds one of the 64
  connection places for a moment. The period is 30 seconds
* runs as the user 65532, with a file system that is read-only outside `/data`, with no
  added capabilities and with `fsGroup: 65532`

The NetworkPolicy carries weight. A peer with no token can hold all 64 connection places and
so keep plugins out ([protocol hardening](protocol-hardening.md)). The kubelet probes from
the node, and a NetworkPolicy does not block that traffic. The README says that the cluster
needs a network plugin that enforces NetworkPolicy. It also says that the operator adds the
egress rule to the homeserver for their own network.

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
   32 or more characters.
4. **The rooms.** Log in as the bot with another Matrix client. Join the rooms. Put the room
   ids in `HERA_ROOMS`.
5. **Cross-signing.** In that client, set cross-signing and the recovery key up. Put the
   recovery key in the Secret. Log that client out.
6. **The start.** Apply the manifests. The log must show the joined rooms.
7. **The acceptance test**, a list with a box for each line. It is the list of the plan:
   * `!ping` in an encrypted room gives `pong`.
   * Two new starts: the account has the device of the configuration and no other, the
     device still shows as verified, and the log of the second start has no error about the
     recovery key.
   * A command during a short new start gets its answer.
   * Stop the bot for three minutes, send a command, start the bot: no answer.
   * Cut the network for five minutes: the plugins get `DISCONNECT` and `CONNECT`, once each.
   * Set a property, start the bot again, read the property back. The job `e2e` does this
     step on each pull request, so the operator can skip it.
8. **What to know.** The age rule: the bot ignores an event whose time stamp differs more
   than 120 seconds from its clock. So the clock of the machine must be right, and a command
   that a user sends while the bot is down for longer gets no answer. The rate limit: the
   homeserver limits the bot as each other user, and the core keeps up to 64 sends in its
   queue. The plugin port: only plugins must reach it.

The runbook uses `hs.example` and placeholder names only.

### Renovate

`renovate.json` gets one rule for the Synapse version in the workflow `e2e.yml`. Renovate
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
