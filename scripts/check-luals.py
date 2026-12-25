#!/usr/bin/env python3
"""Exercise generated policy types over stdio in a disposable LuaLS workspace."""

import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
POLICIES = {
    "scrolling": "scrolling",
    "floating_rust": "floating_rust",
    "floating": ROOT / "share/wadi/plugins/floating/init.lua",
}


def send(server, **message):
    data = json.dumps({"jsonrpc": "2.0", **message}).encode()
    server.stdin.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
    server.stdin.flush()


def receive(server, wanted):
    while True:
        headers = {}
        while (line := server.stdout.readline()) != b"\r\n":
            if not line:
                raise RuntimeError("LuaLS closed stdout")
            key, value = line.split(b":", 1)
            headers[key.lower()] = value
        message = json.loads(server.stdout.read(int(headers[b"content-length"])))
        if "id" in message and "method" in message:
            send(server, id=message["id"], result=None)
        elif wanted(message):
            return message


def request(server, number, method, params):
    send(server, id=number, method=method, params=params)
    reply = receive(server, lambda msg: msg.get("id") == number)
    if "error" in reply:
        raise RuntimeError(reply["error"])
    return reply["result"]


def check(server, workspace, name):
    uri = (workspace / f"{name}.lua").as_uri()
    prefix = f'---@type Wadi.Settings.{name}\nlocal wm = require("wadi").plugin("{name}")\n'
    doc = {"uri": uri, "languageId": "lua", "version": 1, "text": prefix + "wm.\n"}
    send(server, method="textDocument/didOpen", params={"textDocument": doc})
    # The first query can race indexing of the library.
    deadline = time.monotonic() + 10
    while True:
        result = request(server, 2, "textDocument/completion", {
            "textDocument": {"uri": uri}, "position": {"line": 2, "character": 3},
        }) or []
        items = result["items"] if isinstance(result, dict) else result
        fields = {item["label"] for item in items}
        if "snap_distance" in fields:
            break
        if time.monotonic() >= deadline:
            raise RuntimeError(f"{name} missing snap_distance, got {fields}")
        time.sleep(0.1)

    def diagnostics(version, text):
        send(server, method="textDocument/didChange", params={
            "textDocument": {"uri": uri, "version": version},
            "contentChanges": [{"text": prefix + text}],
        })

        def ready(message):
            if message.get("method") != "textDocument/publishDiagnostics":
                return False
            params = message["params"]
            if params["uri"] != uri or params.get("version", version) != version:
                return False
            # LuaLS can clear syntax errors from the incomplete "wm."
            # before publishing semantic diagnostics for the new text.
            return version == 3 or any(
                d.get("code") == "inject-field" for d in params["diagnostics"]
            )

        return receive(server, ready)["params"]["diagnostics"]

    valid = "wm.snap_distance = 12\n"
    errors = diagnostics(2, valid + "wm.columns = 3\n")
    if (
        len(errors) != 1
        or errors[0]["range"]["start"] != {"line": 3, "character": 3}
        or f"Wadi.Settings.{name}" not in errors[0]["message"]
    ):
        raise RuntimeError(f"{name} unexpected diagnostics {errors}")
    if errors := diagnostics(3, valid):
        raise RuntimeError(f"{name} valid assignment rejected {errors}")
    print(f"{name} completed snap_distance, accepted 12, diagnosed columns (inject-field)")


def run(args, root):
    workspace, library = root / "workspace", root / "types"
    workspace.mkdir()
    library.mkdir()
    for name, selector in POLICIES.items():
        data = subprocess.check_output([args.wadi, "--luals", selector], timeout=5)
        (library / f"{name}.lua").write_bytes(data)
    (workspace / ".luarc.json").write_text(json.dumps({"workspace.library": [str(library)]}))
    env = {"PATH": os.environ["PATH"], "HOME": str(root), "LANG": "C.UTF-8"}
    command = [args.server, f"--logpath={root}/log", f"--metapath={root}/meta"]
    version = subprocess.check_output(
        [*command, "--version"], cwd=workspace, env=env, timeout=5, text=True
    )
    print(f"LuaLS {version.strip()}")
    with subprocess.Popen(
        command,
        cwd=workspace, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as server:
        try:
            signal.alarm(40)
            request(server, 1, "initialize", {
                "rootUri": workspace.as_uri(), "capabilities": {},
                "workspaceFolders": [{"uri": workspace.as_uri(), "name": "wadi"}],
            })
            send(server, method="initialized", params={})
            for name in ("floating_rust", "floating"):
                check(server, workspace, name)
            request(server, 3, "shutdown", None)
            send(server, method="exit")
            server.stdin.close()
            if server.wait(timeout=5):
                raise RuntimeError("LuaLS exited unsuccessfully")
        finally:
            signal.alarm(0)
            if server.poll() is None:
                server.kill()


def timeout(*_):
    raise TimeoutError("LuaLS did not complete within 40 seconds")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", default="lua-language-server")
    parser.add_argument("--wadi", default=ROOT / "target/release/wadi")
    signal.signal(signal.SIGALRM, timeout)
    with tempfile.TemporaryDirectory(prefix="wadi-luals-") as tmp:
        run(parser.parse_args(), Path(tmp))
