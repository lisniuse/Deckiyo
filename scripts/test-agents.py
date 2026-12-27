"""Test a real CLI with an isolated profile and a loopback-only model.

Run python scripts/test-agents.py <codex|claude|jcode> <absolute CLI path>.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_body(self, body, status=200, mime="application/json"):
        data = body.encode() if isinstance(body, str) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if "models" in self.path:
            self.send_body({"data": [], "models": []})
        else:
            self.send_body({}, 404)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("content-length", "0")))
        if b"fork-new" in raw and "messages" in self.path and "count_tokens" not in self.path:
            self.server.fork_checked = True
            if b"fork-discard" in raw or b"fork-keep" not in raw:
                self.server.failures.append("Claude fork included the wrong conversation prefix")
        if b"private parent note" in raw or (b"review layout" in raw and b"check names" in raw):
            self.server.failures.append("Parallel assignments shared private context")
        if b"first-studio" in raw and b"queue-studio" not in raw:
            time.sleep(0.9)
        diagnostic = b"Reply with OK only. Do not use tools." in raw
        if diagnostic:
            if self.path.startswith("/temporary/"):
                self.server.profile += 1
                if self.headers.get("x-api-key") != "isolated-profile-fixture":
                    self.server.failures.append("temporary profile credential mismatch")
            self.server.diagnostic = True
            if any(part in raw for part in [b"fixture-guidance", b"fixture-skill", b"deckiyo_present"]):
                self.server.failures.append("diagnostic received project context")
        if b"fixture-guidance" in raw and b"fixture-skill" in raw:
            self.server.guidance = True
        if b"deckiyo_present" in raw:
            self.server.present = True
        events = []

        def sse(kind, **fields):
            body = json.dumps(dict(type=kind, **fields))
            events.append(f"event: {kind}\ndata: {body}\n\n")

        mid = f"msg_{time.time_ns()}"
        call = (self.server.deliver and self.server.streams == 0 and b"local-test-0" in raw)
        args = {"files": ["demo.txt"]}
        # Jcode builds without the automatic Sync wait nudge must still
        # surface the same forbidden tool when explicitly requested.
        bg_check = (self.server.jcode and b"bg-fixture-next" not in raw and
                    (b"bg-fixture-direct" in raw or
                     (b"bg-fixture-question" in raw and b"went to waiting on tools" in raw)))
        if bg_check:
            self.server.background = "direct" if b"bg-fixture-direct" in raw else "automatic"
            call = True
            args = {"action": "list", "intent": "Check for stale tasks"}
        if "responses" in self.path:
            rid = f"resp_{time.time_ns()}"
            item = dict(type="message", id=mid, role="assistant", status="completed",
                        content=[dict(type="output_text", text="local-ok", annotations=[])])
            sse("response.created", response=dict(id=rid, object="response",
                                                  status="in_progress", output=[]))
            if call:
                item = dict(type="function_call", id="fc_demo", call_id="call_demo",
                            namespace="mcp__deckiyo_present", name="deckiyo_present",
                            arguments=json.dumps(args), status="completed")
                sse("response.output_item.added", output_index=0,
                    item=dict(item, arguments="", status="in_progress"))
            else:
                sse("response.output_item.added", output_index=0,
                    item=dict(item, content=[], status="in_progress"))
                sse("response.output_text.delta", item_id=mid, output_index=0,
                    content_index=0, delta="local-ok")
            sse("response.output_item.done", output_index=0, item=item)
            usage = dict(input_tokens=12, output_tokens=4, total_tokens=16)
            sse("response.completed", response=dict(id=rid, status="completed",
                                                    object="response", output=[item], usage=usage))
        elif self.path.startswith("/gateway/chat/completions"):
            if (not diagnostic or self.headers.get("Authorization") != "Bearer gateway-credential-fixture"
                    or json.loads(raw).get("model") != "test-model"):
                self.server.failures.append("gateway profile credential or model mismatch")
            self.server.gateway = True
            for delta, stop in [({"role": "assistant", "content": "local-ok"}, None), ({}, "stop")]:
                event = dict(id=mid, object="chat.completion.chunk", created=1, model="test-model",
                             choices=[dict(index=0, delta=delta, finish_reason=stop)])
                events.append(f"data: {json.dumps(event)}\n\n")
            events.append("data: [DONE]\n\n")
        elif "messages" in self.path:
            request = json.loads(raw)
            if diagnostic and request.get("stream") and request.get("max_tokens") != 8192:
                self.server.failures.append(("diagnostic output limit", request.get("max_tokens")))
            if self.server.jcode and request.get("stream"):
                names = {tool["name"] for tool in request.get("tools", [])}
                if b"local-test-" in raw:
                    permission = "full" if self.server.deliver and b"local-test-1" not in raw else "read"
                    if (request.get("model") != "claude-opus-4-6" or
                            request.get("output_config", {}).get("effort") != "high"):
                        self.server.failures.append("model or effort mismatch")
                elif diagnostic:
                    permission = "chat"
                elif b"temporary-only" in raw:
                    permission = "edit" if "chat" in self.server.checked else "chat"
                else:
                    permission = "read"
                read = {"agentgrep", "read", "ls"}
                edit = read | {"edit", "apply_patch", "write"}
                valid = {"chat": not names, "read": "read" in names and names <= read,
                         "edit": "write" in names and names <= edit, "full": "bash" in names}
                if not valid[permission]:
                    self.server.failures.append((permission, sorted(names)))
                if not diagnostic:
                    self.server.checked.add(permission)
            message = dict(type="message", id=mid, role="assistant", content=[],
                           model=request.get("model", "claude-sonnet-4-5"),
                           stop_reason=None, stop_sequence=None,
                           usage=dict(input_tokens=12, output_tokens=1))
            if not request.get("stream"):
                self.send_body(dict(message, content=[dict(type="text", text="local-ok")],
                                    stop_reason="end_turn"))
                return
            sse("message_start", message=message)
            if call:
                block = dict(type="tool_use", id="toolu_example",
                             name="bg" if bg_check else "mcp__deckiyo_present__deckiyo_present", input={})
                delta = dict(type="input_json_delta", partial_json=json.dumps(args))
            else:
                block = dict(type="text", text="")
                delta = dict(type="text_delta", text="local-ok")
            sse("content_block_start", index=0, content_block=block)
            sse("content_block_delta", index=0, delta=delta)
            sse("content_block_stop", index=0)
            sse("message_delta", delta=dict(stop_reason="tool_use" if call else "end_turn", stop_sequence=None),
                usage=dict(output_tokens=4))
            sse("message_stop")
        else:
            self.send_body({}, 404)
            return
        self.server.streams += 1
        self.send_body("".join(events), mime="text/event-stream")


def test_binary():
    root = Path(__file__).resolve().parents[1]
    result = subprocess.check_output(
        ["cargo", "test", "--release", "--locked", "--no-run", "--message-format=json"],
        cwd=root, text=True)
    for line in result.splitlines():
        message = json.loads(line)
        if (message.get("target", {}).get("name") == "deckiyo"
                and message.get("executable") and message["profile"]["test"]):
            return message["executable"]
    raise RuntimeError("Could not locate the Deckiyo test executable")


def run(executable, agent, cli, home, url):
    project = home / "workspace"
    project.mkdir()
    (project / ".deckiyo-loopback").touch()
    allow = {"SYSTEMROOT", "WINDIR", "PATHEXT", "COMSPEC", "SYSTEMDRIVE", "PATH",
             "PROCESSOR_ARCHITECTURE", "PROGRAMFILES", "PROGRAMFILES(X86)", "NUMBER_OF_PROCESSORS"}
    env = {k: v for k, v in os.environ.items() if k.upper() in allow}
    for name in ["HOME", "USERPROFILE", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA",
                 "XDG_DATA_HOME", "XDG_CONFIG_HOME"]:
        env[name] = str(home)
    for name in ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "JCODE_HOME"]:
        (home / name).mkdir()
        env[name] = str(home / name)
    env.update(DECKIYO_ISOLATED="1", TEST_AGENT=agent, TEST_AGENT_EXE=str(cli),
               TEST_WORKSPACE=str(project), TEST_PYTHON=sys.executable,
               CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
               DISABLE_AUTOUPDATER="1", ANTHROPIC_BASE_URL=url, ANTHROPIC_API_KEY="offline-test",
               DISABLE_TELEMETRY="1", JCODE_NO_UPDATE="1", JCODE_NO_TELEMETRY="1",
               JCODE_DISABLE_TELEMETRY="1", JCODE_NO_BROWSER="1", NO_PROXY="127.0.0.1,localhost",
               HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1")
    (home / "CODEX_HOME/config.toml").write_text(
        'model = "gpt-5.4"\nmodel_provider = "local_mock"\n[model_providers.local_mock]\n'
        f'name = "local_mock"\nbase_url = "{url}/v1"\nwire_api = "responses"\n'
        'env_key = "ANTHROPIC_API_KEY"\nsupports_websockets = false\n', encoding="utf-8")
    (home / "CLAUDE_CONFIG_DIR/.claude.json").write_text('{"hasCompletedOnboarding":true}')
    (home / "JCODE_HOME/config.toml").write_text(
        '[provider]\ndefault_provider = "claude"\ndefault_model = "claude-sonnet-4-5"\n')
    mcp = os.environ.get("DECKIYO_TEST_MCP")
    if mcp:
        env["DECKIYO_TEST_MCP"] = mcp
        env["ENABLE_TOOL_SEARCH"] = "false"
        (project / "demo.txt").write_text("delivery")
    rewind_test = {
        "codex": "rewind::codex::tests::codex_rewind_loopback",
        "jcode": "rewind::jcode::tests::isolated_daemon",
        "claude": "agents::claude::tests::claude_fork_loopback",
    }[agent]
    tests = ["agents::tests::cli_loopback", rewind_test,
             "agents::controls::probe::tests::diagnostic_loopback"]
    if agent == "codex":
        tests.append("studio::tests::runtime_controls")
        if peer := os.environ.get("DECKIYO_TEST_CLAUDE_PEER"):
            env["DECKIYO_TEST_CLAUDE_PEER"] = str(Path(peer).resolve(strict=True))
            tests.append("studio::tests::parallel_team")
    if agent == "jcode":
        tests.append("rewind::tests::acp_new_session_only_receives_retained_text")
        tests.append("agents::jcode::background::sync_wait_loopback")
        tests.append("agents::history::journal::tests::journal_import_loopback")
    for test in tests:
        if agent == "jcode" and test.endswith("diagnostic_loopback"):
            config_dir = home / "JCODE_HOME/config/jcode"
            config_dir.mkdir(parents=True, exist_ok=True)
            (config_dir / "studio.env").write_text("STUDIO_KEY=isolated-profile-fixture\n")
            with (home / "JCODE_HOME/config.toml").open("a", encoding="utf-8") as config:
                config.write('\n[providers.studio]\ntype = "anthropic-compatible"\n'
                             f'base_url = "{url}/temporary"\nauth = "header"\nauth_header = "x-api-key"\n'
                             'api_key_env = "STUDIO_KEY"\nenv_file = "studio.env"\n'
                             'default_model = "claude-opus-4-6"\nmodels = [{id = "claude-opus-4-6"}]\n')
                config.write('\n[providers.gateway]\ntype = "openai-compatible"\n'
                             f'base_url = "{url}/gateway"\nauth = "bearer"\n'
                             'api_key = "gateway-credential-fixture"\ndefault_model = "test-model"\n'
                             'models = [{id = "test-model", context_window = 16384}]\n')
        proc = subprocess.run([executable, "--exact", test, "--ignored", "--nocapture"],
                              cwd=project, env=env, capture_output=True, timeout=90)
        print(proc.stdout.decode(errors="replace"))
        if proc.returncode or b"1 passed" not in proc.stdout:
            raise RuntimeError(proc.stderr.decode(errors="replace"))


def main():
    agent = sys.argv[1]
    if agent not in ("codex", "claude", "jcode"):
        raise ValueError("Choose codex, claude or jcode")
    cli = Path(sys.argv[2]).resolve(strict=True)
    executable = test_binary()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
            server.jcode = agent == "jcode"
            server.background = None
            server.checked, server.failures = set(), []
            server.fork_checked = False
            server.streams = 0
            server.present = False
            server.guidance = False
            server.diagnostic = False
            server.profile = 0
            server.gateway = False
            server.deliver = bool(os.environ.get("DECKIYO_TEST_MCP"))
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                run(executable, agent, cli, Path(tmp), f"http://127.0.0.1:{server.server_port}")
                if os.environ.get("DECKIYO_TEST_MCP"):
                    print("MCP tool advertised", server.present)
                if server.jcode:
                    if server.profile != 2 or not server.gateway:
                        raise RuntimeError("A diagnostic did not reach the configured profile")
                    if not server.background:
                        raise RuntimeError("Jcode did not attempt the restricted background tool")
                    print("Jcode background denial verified", server.background)
                    print("Jcode profile routing verified for both message protocols")
                    print("Jcode tool profiles", sorted(server.checked))
                    expected = {"read", "chat", "edit"} | ({"full"} if server.deliver else set())
                    if server.failures or server.checked != expected:
                        raise RuntimeError(f"Jcode profile checks failed {server.failures}")
                if agent == "claude" and not server.fork_checked:
                    raise RuntimeError("Claude did not send the forked message")
                if not server.guidance:
                    raise RuntimeError("Missing instructions or skill")
                if not server.diagnostic or server.failures:
                    raise RuntimeError(f"Model diagnostic failed {server.failures}")
                if server.streams < 7:
                    raise RuntimeError("Missing loopback streams")
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
