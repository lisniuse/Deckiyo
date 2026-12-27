"""Exercise both model-test buttons with a real CodeWhale binary and a local HTTP fixture."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        model = data.get("model")
        self.server.checks.append((
            model, self.path == "/v1/chat/completions",
            data.get("messages") == [{"role": "user", "content": "hi"}],
            data.get("max_tokens") == 1, not data.get("tools"),
            self.headers.get("X-Project") == "original",
            self.headers.get("Authorization") == "Bearer local-test",
        ))
        if model == "denied":
            self.send_response(401)
            body = {"error": {"message": "mock", "type": "invalid_request_error"}}
        else:
            self.send_response(200)
            body = dict(id="mock", model=model, object="chat.completion", created=1,
                        choices=[dict(index=0, finish_reason="stop",
                                      message=dict(role="assistant", content="Hi"))],
                        usage=dict(prompt_tokens=1, completion_tokens=1, total_tokens=2))
        payload = json.dumps(body).encode()
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def main():
    cli = Path(sys.argv[1]).resolve(strict=True)
    build = subprocess.check_output(
        ["cargo", "test", "--release", "--locked", "--no-run", "--message-format=json"],
        cwd=Path(__file__).resolve().parents[1], text=True)
    exe = next(obj["executable"] for obj in map(json.loads, build.splitlines())
               if obj.get("executable") and obj["target"]["name"] == "deckiyo")
    d = tempfile.mkdtemp(prefix="pilotdeck-models-")
    try:
        run_test(exe, cli, d)
    finally:
        # CodeWhale protects its bundled plugin snapshot on Windows.
        shutil.rmtree(d, ignore_errors=os.name == "nt")


def run_test(exe, cli, d):
    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        root = Path(d) / "state"
        root.mkdir()
        (root / "route-test-marker").touch()
        env = {k: v for k, v in os.environ.items() if k.upper() in {
            "PATH", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "WINDIR", "PATHEXT", "LANG"}}
        for name in ("TMP", "TEMP", "USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA"):
            env[name] = d
        env.update(CODEWHALE_HOME=str(root), CODEWHALE_TELEMETRY="0", CODEWHALE_SECRET_BACKEND="file",
                   CODEWHALE_UPDATE_MODE="off", GATEWAY_API_KEY="local-test",
                   PILOTDECK_CLI=str(cli), PILOTDECK_PORT=str(server.server_port))
        server.checks = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run = subprocess.run(
                [exe, "--ignored", "--exact", "routes::tests::isolated_provider_probe"],
                env=env, cwd=d, capture_output=True, timeout=95)
            print((run.stdout + run.stderr).decode("utf8", "replace"), flush=True)
            run.check_returncode()
            if b"1 passed" not in run.stdout:
                raise RuntimeError("The model probe did not run")
            assert server.checks == [(model,) + (True,) * 6 for model in ("probe-v1", "denied")]
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
