"""Exercise two real CodeWhale processes with an isolated, loopback-only model.

Run with Python 3.10+ and pass the path to the local CodeWhale executable.
"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def fixture(root):
    # Neither request can receive a response before the other has arrived.
    gate = threading.Barrier(2, timeout=25)

    class Model(BaseHTTPRequestHandler):
        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            messages = json.dumps(data["messages"])
            if "follow alpha" in messages:
                reply = "follow"
            else:
                reply = "alpha" if "parallel alpha" in messages else "beta"
                gate.wait()
                (root / "overlapped").touch()
                if reply == "alpha":
                    # Force the second conversation to finish and save first.
                    for _ in range(300):
                        try:
                            history = (root / "pilot" / "history.json").read_text(encoding="utf8")
                            if any(c["title"] == "parallel beta" and c["session"]
                                   and c["turns"][0]["answer"] == "reply beta"
                                   for c in json.loads(history)):
                                break
                        except OSError:
                            pass
                        time.sleep(0.05)

            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for part in ("reply ", reply, None):
                choice = dict(index=0, delta={"content": part} if part else {},
                              finish_reason=None if part else "stop")
                chunk = dict(id="fixture-" + reply, object="chat.completion.chunk",
                             model="deepseek-flash", created=int(time.time()), choices=[choice])
                self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
            self.wfile.write(b"data: [DONE]\n\n")

    return ThreadingHTTPServer(("127.0.0.1", 0), Model)


@contextmanager
def workspace():
    root = Path(tempfile.mkdtemp(prefix="pilotdeck-parallel-"))
    try:
        yield root
    finally:
        # Leave CodeWhale's read-only plugin snapshots alone on Windows.
        # Do not attempt to change the permissions of protected files.
        shutil.rmtree(root, ignore_errors=os.name == "nt")
        if root.exists():
            print(f"Some fixture files were retained in {root}", file=sys.stderr)


def main():
    cli = Path(sys.argv[1]).resolve(strict=True)
    with workspace() as root, fixture(root) as server:
        (root / "isolated-parallel").touch()
        url = f"http://127.0.0.1:{server.server_port}"
        build = subprocess.check_output(
            ["cargo", "test", "--release", "--locked", "--no-run", "--message-format=json"],
            cwd=Path(__file__).resolve().parents[1], text=True)
        exe = next(item["executable"] for item in map(json.loads, build.splitlines())
                   if item.get("executable") and item["target"]["name"] == "deckiyo")
        env = {k: v for k, v in os.environ.items() if k.upper() in {
            "PATH", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "WINDIR", "PATHEXT", "LANG"}}
        for name in ("TMP", "TEMP", "USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA"):
            env[name] = str(root)
        env.update(CODEWHALE_HOME=str(root / "state"),
                   DEEPSEEK_API_KEY="local-test", DEEPSEEK_BASE_URL=url,
                   CODEWHALE_TELEMETRY="0", CODEWHALE_SECRET_BACKEND="file",
                   CODEWHALE_UPDATE_MODE="off", PILOTDECK_CLI=str(cli),
                   PILOTDECK_STUB=url, PILOTDECK_WORK=str(root))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run = subprocess.run(
                [exe, "tests::parallel::cli_parallel", "--exact", "--ignored", "--nocapture"],
                cwd=root, env=env, capture_output=True, timeout=120)
            print((run.stdout + run.stderr).decode("utf8", "replace"), flush=True)
            if not run.returncode and b"1 passed" not in run.stdout:
                raise RuntimeError("The parallel CLI test did not run")
            return run.returncode
        finally:
            server.shutdown()


if __name__ == "__main__":
    sys.exit(main())
