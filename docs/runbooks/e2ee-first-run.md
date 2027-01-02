# Runbook: the first start of the bot

This runbook takes an operator from an empty Matrix account to a bot that answers in an
encrypted room. Its last part is the acceptance test of a release. The design is
[`docs/designs/deployment.md`](../designs/deployment.md), and the example manifests are in
[`deploy/`](../../deploy/README.md).

The examples use the homeserver `hs.example` and the account `@hera:hs.example`. Use your own
names.

## Before you start

You need:

- an account for the bot on the homeserver, with a password
- a Matrix client for a person, such as Element
- a Kubernetes cluster with `kubectl`, or another way to run the two images
- a clock on the machine of the bot that is right. Step 8 has the reason

## 1. The account

Make the account of the bot on the homeserver, for example `@hera:hs.example`. Keep the
password in your password manager. The password goes into no file of the bot.

## 2. The manual login

The bot does not log in with a password. You log in once by hand, and the bot uses the access
token and the device id of that login. Choose a device id, for example `HERABOT`.

```bash
curl -s https://hs.example/_matrix/client/v3/login \
  -H 'Content-Type: application/json' \
  -d '{
    "type": "m.login.password",
    "identifier": {"type": "m.id.user", "user": "hera"},
    "password": "<the password>",
    "device_id": "HERABOT",
    "initial_device_display_name": "hera"
  }'
```

The answer has `access_token` and `device_id`. Keep both for step 3. Do not log this session
out: a logout makes the access token invalid.

## 3. The secret

Make the Secret `hera` in the namespace `hera`, with the secret tool of your cluster.
[`deploy/secret.example.yaml`](../../deploy/secret.example.yaml) lists the keys:

| Key | Value |
| --- | --- |
| `HERA_ACCESS_TOKEN` | The access token of step 2. |
| `HERA_DEVICE_ID` | The device id of step 2. |
| `HERA_STORE_PASSPHRASE` | A random text. It protects the store of the bot on the volume. |
| `HERA_PLUGIN_TOKEN` | A random text of 32 to 1024 characters, with no space, quote or backslash. Each plugin gets the same value. |
| `HERA_RECOVERY_KEY` | The recovery key of step 5. |

This command gives a random text that fits both rules:

```bash
openssl rand -hex 32
```

The values that are no secret go into the Deployment of the core, in `deploy/hera.yaml`:
`HERA_HOMESERVER_URL`, `HERA_USER_ID`, `HERA_ROOMS` and `HERA_ADMINS`.

## 4. The rooms

The bot never joins a room by itself.

1. Log in as the bot with the Matrix client, with the password.
2. Join each room where the bot must work, or accept the invitations.
3. Copy the id of each room. It starts with `!`.
4. Put the room ids in `HERA_ROOMS`, with commas between them. The bot ignores each other
   room.

## 5. Cross-signing

In the same client session:

1. Turn cross-signing and the key backup on. The client gives a recovery key.
2. Put the recovery key in the Secret, as `HERA_RECOVERY_KEY`.
3. Log the client out. The device of step 2 stays.

With the recovery key, the device of the bot gets the cross-signing keys at its first start
and shows as verified.

## 6. The start

```bash
kubectl apply -k deploy/
kubectl -n hera logs deploy/hera
```

The log of the core must show these two lines:

- `the first sync worked`, with the list of the joined rooms
- `the bot listens for plugins`

The pod of the ping plugin can start again a few times until the core listens. Then its log
shows `the plugin has a connection to the core`.

After the first start that shows the device as verified, you can remove `HERA_RECOVERY_KEY`
from the Secret.

## 7. The acceptance test

Do this test at the first start and for each new version.

- [ ] Write `!ping` in an encrypted room of the bot. The bot answers `pong` as a reply.
- [ ] Start the core again two times. After that:
  - the account has the device of step 2 and no other device
  - the device still shows as verified
  - the log of the second start has no error about the recovery key
- [ ] Start the core again, and write `!ping` in the first seconds. The bot answers after
  its start.
- [ ] Stop the core for three minutes. Write `!ping`. Start the core. The bot gives no answer
  to that message. Step 8 has the reason.
- [ ] Cut the network of the core for five minutes. The log of a plugin shows that it got the
  event `DISCONNECT` once and then `CONNECT` once. The ping plugin does not log events, so
  use a plugin that does.
- [ ] A property of a plugin is still there after a new start. You have no tool for this
  check. The CI job `e2e` does it for each pull request and before each release.

## 8. What to know

- **The age rule.** The bot ignores each event whose time stamp differs more than 120 seconds
  from its own clock. So the clock of the machine must be right. A command that a user sends
  while the bot is down for more than two minutes gets no answer.
- **The rate limit.** The homeserver limits the bot as each other user. The core keeps up to
  64 sends in a queue. When the queue is full, a plugin gets the failure `busy`.
- **The plugin port.** Only plugins must reach port 7878. A peer with no token can hold all
  64 connection places and so keep the plugins out. The NetworkPolicy of the example does
  this in Kubernetes.
- **One copy.** Never run two copies of the core for one account.
