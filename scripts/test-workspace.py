"""Exercise CodeWhale controls and cancellation in disposable local profiles.

Pass the absolute path to a trusted CodeWhale CLI. These tests use file-backed
dummy credentials and never point the CLI at an existing workspace or account.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading

TESTS = (
    "preferences::instructions::tests::native_cli_reads_saved_sources",
    "tests::native_pages",
    "routes::route_roundtrip",
    "manage::tests::native_management",
    "tests::cli_roundtrip",
    "tests::cli_lifecycle",
)


class LocalModel(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        body = json.dumps(dict(object="list", data=[
            dict(id="deepseek-flash", object="model", owned_by="local")
        ])).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls += 1
        if self.server.lifecycle and self.server.calls in (1, 3):
            # Leave the initial prompt and the follow-up pending until the UI
            # has cancelled their respective CLI processes.
            if "withdraw" not in str(payload.get("messages", [])):
                self.send_error(400)
                return
            (self.server.root / "in_progress").touch()
            self.server.finished.wait(timeout=30)
            return

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for chunk in ("PilotDeck test ", "OK", None):
            choice = dict(index=0, delta={"content": chunk} if chunk else {},
                          finish_reason=None if chunk else "stop")
            record = dict(id="local", model="deepseek-flash", object="chat.completion.chunk",
                          created=0, choices=[choice])
            self.wfile.write(("data: " + json.dumps(record) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def run_test(exe, cli, test, root):
    state = root / (".codewhale" if test == "manage::tests::native_management" else "state")
    state.mkdir()
    (root / "isolated-management").touch()
    (state / "pilotdeck-test-marker").touch()
    if test == "routes::route_roundtrip":
        (state / "route-test-marker").touch()
        # The provider editor must preserve existing, unrelated preferences.
        (state / "config.toml").write_text("allow_shell = false\n", encoding="utf8")
    env = {k: v for k, v in os.environ.items() if k.upper() in {
        "PATH", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "WINDIR", "PATHEXT", "LANG"}}
    for key in ("USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "TMP", "TEMP",
                "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"):
        env[key] = str(root)
    with ThreadingHTTPServer(("127.0.0.1", 0), LocalModel) as server:
        server.root = root
        server.calls = 0
        server.lifecycle = test == "tests::cli_lifecycle"
        server.finished = threading.Event()
        url = f"http://127.0.0.1:{server.server_port}"
        env.update(CODEWHALE_HOME=str(state), CODEWHALE_SECRET_BACKEND="file",
                   CODEWHALE_UPDATE_MODE="off", CODEWHALE_TELEMETRY="0",
                   PILOTDECK_CLI=str(cli), PILOTDECK_INSTRUCTION_CLI=str(cli),
                   PILOTDECK_WORK=str(root), PILOTDECK_ISOLATED_TEST="1",
                   NO_PROXY="localhost,127.0.0.1", HTTP_PROXY="http://127.0.0.1:1",
                   HTTPS_PROXY="http://127.0.0.1:1", PILOTDECK_STUB=url, DEEPSEEK_BASE_URL=url)
        if test in ("tests::cli_roundtrip", "tests::cli_lifecycle"):
            env["DEEPSEEK_API_KEY"] = "local-test"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run = subprocess.run([exe, "--exact", "--ignored", test, "--nocapture"],
                                 env=env, cwd=root, capture_output=True, timeout=120)
            print((run.stdout + run.stderr).decode("utf8", "replace"), flush=True)
            run.check_returncode()
            if b"1 passed" not in run.stdout:
                raise RuntimeError(f"Missing integration test {test}")
            expected = 3 if "tests::cli_" in test else 0
            if server.calls != expected:
                raise RuntimeError(f"Unexpected model request count for {test}: {server.calls}")
        finally:
            server.finished.set()
            server.shutdown()


def main():
    cli = Path(sys.argv[1]).resolve(strict=True)
    build = subprocess.check_output(
        ["cargo", "test", "--release", "--locked", "--no-run", "--message-format=json"],
        cwd=Path(__file__).resolve().parents[1], text=True)
    exe = next(item["executable"] for item in map(json.loads, build.splitlines())
               if item.get("executable") and item["target"]["name"] == "deckiyo")
    for test in TESTS:
        root = Path(tempfile.mkdtemp(prefix="deckiyo-workspace-test-"))
        try:
            run_test(exe, cli, test, root)
        finally:
            # CodeWhale can protect read-only plugin snapshots on Windows.
            shutil.rmtree(root, ignore_errors=os.name == "nt")


if __name__ == "__main__":
    main()
