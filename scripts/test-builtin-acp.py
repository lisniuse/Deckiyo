"""Test built-in ACP backends with a temporary profile and a local model.
Run python scripts/test-builtin-acp.py agy|opencode <absolute executable>.
Antigravity only performs a handshake. OpenCode verifies local turns, native history, rewind and temporary storage.
"""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


class Local(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"object":"list","data":[{"id":"local-test","object":"model"}]}')

    def do_POST(self):
        msg = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert msg["model"] == "local-test"
        raw = json.dumps(msg.get("messages"))
        if "second-message" in raw and "first-message" in raw:
            self.server.resumed = True
        base = dict(id="chatcmpl_test", object="chat.completion.chunk", model="local-test", created=1)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, finish in [({"role": "assistant", "content": "local-answer"}, None), ({}, "stop")]:
            x = dict(**base, choices=[dict(index=0, delta=delta, finish_reason=finish)])
            self.wfile.write(("data: " + json.dumps(x) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def main():
    agent = sys.argv[1]
    if agent not in ("agy", "opencode"):
        raise ValueError("expected agy or opencode")
    cli = Path(sys.argv[2]).resolve(strict=True)
    root = Path(__file__).resolve().parents[1]
    out = subprocess.check_output(
        ["cargo", "test", "--release", "--locked", "--no-run", "--message-format=json"],
        cwd=root, text=True)
    executable = next(m["executable"] for m in map(json.loads, out.splitlines())
                      if m.get("target", {}).get("name") == "deckiyo" and m.get("executable")
                      and m["profile"]["test"])
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        project = Path(tmp) / "workspace"
        project.mkdir()
        (project / ".deckiyo-loopback").touch()
        env = {k: v for k, v in os.environ.items() if k.upper() in {
            "SYSTEMROOT", "WINDIR", "PATHEXT", "COMSPEC", "SYSTEMDRIVE", "PATH",
            "PROGRAMFILES", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS"}}
        for key in ["TEMP", "TMP", "TMPDIR", "USERPROFILE", "HOME", "LOCALAPPDATA",
                    "APPDATA", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME",
                    "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"]:
            env[key] = tmp
        env.update(DECKIYO_ISOLATED="1", TEST_AGENT=agent, TEST_AGENT_EXE=str(cli),
                   TEST_WORKSPACE=str(project), AGY_CLI_DISABLE_AUTO_UPDATE="true",
                   OPENCODE_DISABLE_AUTOUPDATE="1", OPENCODE_DISABLE_MODELS_FETCH="1",
                   HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1",
                   NO_PROXY="localhost,127.0.0.1")
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Local) as server:
            server.resumed = False
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                url = f"http://127.0.0.1:{server.server_port}/v1"
                config = {"provider": {"decktest": {
                    "npm": "@ai-sdk/openai-compatible", "name": "DeckTest",
                    "options": {"baseURL": url, "apiKey": "offline-test"},
                    "models": {"local-test": {"name": "Local Test"}}}},
                    "model": "decktest/local-test", "small_model": "decktest/local-test",
                    "enabled_providers": ["decktest"]}
                env["OPENCODE_CONFIG_CONTENT"] = json.dumps(config)
                (project / "opencode.json").write_text(json.dumps(config))
                test = "agents::builtin_acp::history::tests::builtin_cli_loopback"
                run = subprocess.run([executable, "--exact", test, "--ignored", "--nocapture"],
                                     cwd=project, env=env, timeout=120, capture_output=True)
                print(agent, run.stdout.decode(errors="replace"))
                if run.returncode or b"1 passed" not in run.stdout:
                    raise RuntimeError(run.stderr.decode(errors="replace"))
                if agent == "opencode" and not server.resumed:
                    raise RuntimeError("Missing context on the second turn")
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
