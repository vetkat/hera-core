"""The test with a homeserver: the two images against a throwaway Synapse container.

Run it from the root of the repository:

    python3 -m tools.e2e <image of the core> <image of the ping plugin>

It needs the command `docker`. It prints PASS and exits with 0, or it prints the logs of the
containers and exits with 1. docs/designs/deployment.md says what the test proves.
"""

import hashlib
import hmac
import json
import os
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

SYNAPSE_IMAGE = os.environ.get("SYNAPSE_IMAGE", "matrixdotorg/synapse:v1.167.1")
SERVER_NAME = "hs.test"
LIMIT = 60  # seconds for each wait


class Failure(Exception):
    """The test failed. The text says what the test waited for."""


# The pure functions. tools/tests/test_e2e.py has their tests.


def encode_frame(obj) -> bytes:
    """A frame of the plugin protocol: the length in decimal digits, then the JSON text."""
    payload = json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode()
    return str(len(payload)).encode() + payload


def decode_frame(data: bytes):
    """The first frame of `data` as (object, rest), or None when it is not complete."""
    data = data.lstrip(b"\r\n")
    digits = 0
    while digits < len(data) and data[digits:digits + 1].isdigit():
        digits += 1
    if digits == 0 or digits == len(data):
        return None
    end = digits + int(data[:digits])
    if len(data) < end:
        return None
    return json.loads(data[digits:end]), data[end:]


def registration_mac(secret: str, nonce: str, user: str, password: str, admin: bool) -> str:
    """The signature that the registration API of Synapse wants."""
    words = [nonce, user, password, "admin" if admin else "notadmin"]
    return hmac.new(secret.encode(), b"\x00".join(w.encode() for w in words),
                    hashlib.sha1).hexdigest()


def is_reply(event: dict, bot: str, body: str, target: str) -> bool:
    """True for a text message of `bot` with `body` that is a reply to the event `target`."""
    content = event.get("content", {})
    replied = content.get("m.relates_to", {}).get("m.in_reply_to", {}).get("event_id")
    return (event.get("type") == "m.room.message" and event.get("sender") == bot
            and content.get("body") == body and replied == target)


def shared_secret(config_text: str):
    """The shared secret for registration in a Synapse configuration, or None."""
    found = re.search(r'^registration_shared_secret:\s*"?([^"\n]+)"?\s*$', config_text, re.M)
    return found.group(1) if found else None


# The shell: Docker, HTTP and the plugin socket.


def docker(*args, check=True, env=None) -> str:
    result = subprocess.run(["docker", *args], capture_output=True, text=True, env=env)
    if check and result.returncode != 0:
        raise Failure(f"docker {args[0]} failed: {result.stderr.strip()}")
    return result.stdout + result.stderr


def host_port(container: str, port: int) -> int:
    """The port on 127.0.0.1 that Docker gave to `port` of the container."""
    return int(docker("port", container, str(port)).strip().splitlines()[0].rsplit(":", 1)[1])


def wait_for(what: str, probe, limit: float = LIMIT, pause: float = 0.5):
    """Calls `probe` until it gives a value that is not None."""
    end = time.monotonic() + limit
    while time.monotonic() < end:
        value = probe()
        if value is not None:
            return value
        time.sleep(pause)
    raise Failure(f"no {what} within {limit} seconds")


def wait_for_log(container: str, line: str):
    def probe():
        if line in docker("logs", container, check=False):
            return True
        state = docker("inspect", "-f", "{{.State.Running}}", container, check=False).strip()
        if state != "true":
            raise Failure(f"the container {container} ended before the line `{line}`")
        return None
    wait_for(f"log line `{line}` of {container}", probe)


class Homeserver:
    """The client API of the throwaway homeserver."""

    def __init__(self, base: str):
        self.base = base

    def call(self, method: str, path: str, body=None, token=None):
        request = urllib.request.Request(self.base + path, method=method)
        if body is not None:
            request.data = json.dumps(body).encode()
            request.add_header("Content-Type", "application/json")
        if token:
            request.add_header("Authorization", f"Bearer {token}")
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                return json.loads(response.read() or b"{}")
        except urllib.error.HTTPError as error:
            raise Failure(f"{method} {path}: {error.code} {error.read().decode()[:300]}")

    def healthy(self):
        try:
            urllib.request.urlopen(self.base + "/health", timeout=5).read()
            return True
        except OSError:
            return None

    def register(self, secret: str, user: str, password: str) -> str:
        """Makes an account. Returns the access token of its first device."""
        nonce = self.call("GET", "/_synapse/admin/v1/register")["nonce"]
        body = {"nonce": nonce, "username": user, "password": password, "admin": False,
                "mac": registration_mac(secret, nonce, user, password, admin=False)}
        return self.call("POST", "/_synapse/admin/v1/register", body)["access_token"]

    def login(self, user: str, password: str, device_id: str) -> str:
        """The manual login of the runbook. Returns the access token."""
        body = {"type": "m.login.password", "password": password, "device_id": device_id,
                "identifier": {"type": "m.id.user", "user": user},
                "initial_device_display_name": "hera"}
        return self.call("POST", "/_matrix/client/v3/login", body)["access_token"]

    def send(self, token: str, room: str, text: str) -> str:
        path = (f"/_matrix/client/v3/rooms/{urllib.parse.quote(room)}"
                f"/send/m.room.message/{secrets.token_hex(8)}")
        return self.call("PUT", path, {"msgtype": "m.text", "body": text}, token)["event_id"]

    def events(self, token: str, room: str) -> list:
        path = f"/_matrix/client/v3/rooms/{urllib.parse.quote(room)}/messages?dir=b&limit=50"
        return self.call("GET", path, token=token)["chunk"]


class PluginSocket:
    """One connection of a plugin to the core, with the plugin protocol."""

    def __init__(self, port: int, token: str, plugin_id: str):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=15)
        self.buffer = b""
        self.request("hello", [token, plugin_id, "e2e"])

    def request(self, action: str, params: list) -> dict:
        self.sock.sendall(encode_frame({"do": action, "params": params}))
        while True:
            decoded = decode_frame(self.buffer)
            if decoded:
                message, self.buffer = decoded
                if "event" in message:
                    continue
                if not message.get("success"):
                    raise Failure(f"the core refused `{action}`: {message}")
                return message
            chunk = self.sock.recv(65536)
            if not chunk:
                raise Failure(f"the core closed the connection during `{action}`")
            self.buffer += chunk

    def close(self):
        self.sock.close()


def plugin_socket(core: str, token: str) -> PluginSocket:
    """A plugin connection. It tries until the published port takes a hello."""
    def probe():
        try:
            return PluginSocket(host_port(core, 7878), token, "e2e")
        except (OSError, Failure):
            return None
    return wait_for("plugin connection to the core", probe)


def run(core_image: str, plugin_image: str) -> None:
    run_id = secrets.token_hex(4)
    names = {key: f"hera-e2e-{run_id}-{key}" for key in ("net", "hs", "core", "ping", "data")}
    work = tempfile.mkdtemp(prefix="hera-e2e-")
    os.chmod(work, 0o755)
    plugin_token = secrets.token_hex(24)
    try:
        docker("network", "create", names["net"])
        identity = ["-e", f"UID={os.getuid()}", "-e", f"GID={os.getgid()}"]
        docker("run", "--rm", "-v", f"{work}:/data", *identity,
               "-e", f"SYNAPSE_SERVER_NAME={SERVER_NAME}", "-e", "SYNAPSE_REPORT_STATS=no",
               SYNAPSE_IMAGE, "generate")
        with open(os.path.join(work, "homeserver.yaml"), encoding="utf-8") as config:
            secret = shared_secret(config.read())
        if not secret:
            raise Failure("the generated Synapse configuration has no shared secret")
        docker("run", "-d", "--name", names["hs"], "--network", names["net"],
               "--network-alias", "hs", "-v", f"{work}:/data", *identity,
               "-p", "127.0.0.1::8008", SYNAPSE_IMAGE)
        hs = Homeserver(f"http://127.0.0.1:{host_port(names['hs'], 8008)}")
        wait_for("answer of the homeserver", hs.healthy, limit=120)

        bot = f"@hera:{SERVER_NAME}"
        bot_password = secrets.token_hex(16)
        # The registration makes a device of its own. The bot must have one device, so that
        # session ends before the manual login.
        hs.call("POST", "/_matrix/client/v3/logout", {}, hs.register(secret, "hera", bot_password))
        user_token = hs.register(secret, "user", secrets.token_hex(16))
        bot_token = hs.login("hera", bot_password, "HERAE2E")
        room = hs.call("POST", "/_matrix/client/v3/createRoom",
                       {"preset": "private_chat", "invite": [bot]}, user_token)["room_id"]
        hs.call("POST", f"/_matrix/client/v3/join/{urllib.parse.quote(room)}", {}, bot_token)

        core_env = {
            "HERA_HOMESERVER_URL": "http://hs:8008",
            "HERA_USER_ID": bot,
            "HERA_DEVICE_ID": "HERAE2E",
            "HERA_ACCESS_TOKEN": bot_token,
            "HERA_STORE_PASSPHRASE": secrets.token_hex(16),
            "HERA_PLUGIN_TOKEN": plugin_token,
            "HERA_ROOMS": room,
        }

        def start_core():
            flags = [flag for name in core_env for flag in ("-e", name)]
            docker("run", "-d", "--name", names["core"], "--network", names["net"],
                   "--network-alias", "core", "-v", f"{names['data']}:/data",
                   "-p", "127.0.0.1::7878", *flags, core_image,
                   env={**os.environ, **core_env})
            wait_for_log(names["core"], "the bot listens for plugins")

        start_core()
        docker("run", "-d", "--name", names["ping"], "--network", names["net"],
               "-e", "HERA_PLUGIN_TOKEN", "-e", "HERA_CORE_ADDR=core:7878", plugin_image,
               env={**os.environ, "HERA_PLUGIN_TOKEN": plugin_token})
        wait_for_log(names["ping"], "the plugin has a connection to the core")

        def pong_for(targets):
            def probe():
                for event in hs.events(user_token, room):
                    if any(is_reply(event, bot, "pong", target) for target in targets):
                        return True
                return None
            return probe

        # The plugin may not have its command yet, so the command goes out more than once.
        # A reply to each of them counts.
        sent = []

        def ping():
            sent.append(hs.send(user_token, room, "!ping"))
            return wait_or_none(pong_for(sent), limit=10)

        wait_for("reply `pong` to `!ping`", ping, pause=0)
        print("ok: !ping gives pong", flush=True)

        value = secrets.token_hex(8)
        plugin = plugin_socket(names["core"], plugin_token)
        plugin.request("property", ["set", "kept", value])
        plugin.close()

        docker("rm", "-f", names["core"])
        start_core()
        plugin = plugin_socket(names["core"], plugin_token)
        found = plugin.request("property", ["get", "kept"]).get("value")
        plugin.close()
        if found != value:
            raise Failure(f"the property is `{found}` after the new start, not `{value}`")
        print("ok: a property is still there after a new start", flush=True)

        # The plugin may still wait to connect again.
        sent.clear()
        wait_for("reply `pong` after the new start", ping, pause=0)
        print("ok: the plugin answers again after the new start", flush=True)

        devices = hs.call("GET", "/_matrix/client/v3/devices", token=bot_token)["devices"]
        if [device["device_id"] for device in devices] != ["HERAE2E"]:
            raise Failure(f"the bot has other devices than the one of the login: {devices}")
        print("ok: the bot has one device", flush=True)
    except BaseException:
        for key in ("hs", "core", "ping"):
            print(f"----- the log of {key} -----", file=sys.stderr)
            print(docker("logs", "--tail", "80", names[key], check=False), file=sys.stderr)
        raise
    finally:
        for key in ("ping", "core", "hs"):
            docker("rm", "-f", names[key], check=False)
        docker("volume", "rm", names["data"], check=False)
        docker("network", "rm", names["net"], check=False)
        shutil.rmtree(work, ignore_errors=True)


def wait_or_none(probe, limit: float):
    """As `wait_for`, but None at the end of the limit."""
    try:
        return wait_for("", probe, limit=limit)
    except Failure:
        return None


def main(argv: list) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    if not shutil.which("docker"):
        print("FAIL: the command `docker` is not there", file=sys.stderr)
        return 1
    try:
        run(argv[1], argv[2])
    except (Failure, OSError, KeyError, ValueError) as failure:
        print(f"FAIL: {type(failure).__name__}: {failure}", file=sys.stderr)
        return 1
    print("PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
