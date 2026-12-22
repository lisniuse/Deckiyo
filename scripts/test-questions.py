"""Offline question, cancellation, desktop action and resume test with real CodeWhale."""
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


class Model(BaseHTTPRequestHandler):
    output_attempts = 0
    rewind_attempts = 0

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        tools = {item["function"]["name"] for item in data.get("tools", [])}
        schedules = "--schedules" in sys.argv
        deliver = "--deliverables" in sys.argv
        studio = "--studio" in sys.argv
        if not schedules and not deliver and not studio:
            assert {"request_user_input", "pilotdeck_schedule", "pilotdeck_skill",
                    "pilotdeck_mcp", "pilotdeck_model"} <= tools, tools
        text = json.dumps(data["messages"])
        replies = [m for m in data["messages"] if m["role"] == "tool"]
        rewind = "--rewind" in sys.argv
        if studio:
            if not data.get("stream"):
                body = json.dumps(dict(id="fixture", object="chat.completion", created=int(time.time()),
                                       model="deepseek-flash", choices=[dict(index=0, finish_reason="stop",
                                       message=dict(role="assistant", content="Completed fixture work."))],
                                       usage=dict(prompt_tokens=12, completion_tokens=3, total_tokens=15))).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            if "first-studio" in text and "queue-studio" not in text:
                time.sleep(0.9)
            delta, finish = dict(content="studio-ok"), "stop"
        elif rewind:
            Model.rewind_attempts += 1
            assert "rewind-keep" in text
            if "rewind-write" not in text:
                delta, finish = dict(content="retained"), "stop"
            elif not replies:
                assert "write" in tools
                args = dict(path="rewind.txt", content="fixture")
                call = dict(index=0, id="fixture-write", type="function",
                            function=dict(name="write", arguments=json.dumps(args)))
                delta, finish = dict(tool_calls=[call]), "tool_calls"
            else:
                assert "rewind.txt" in str(replies[-1])
                delta, finish = dict(content="created"), "stop"
        elif deliver:
            assert "present" in tools, sorted(tools)
            if replies:
                assert "Presented 2 files" in str(replies[-1]), replies[-1]
                delta, finish = dict(content="Files ready"), "stop"
            else:
                args = dict(files=["daily.md", "output/chart.csv"])
                call = dict(index=0, id="delivery", type="function",
                            function=dict(name="present", arguments=json.dumps(args)))
                delta, finish = dict(tool_calls=[call]), "tool_calls"
        elif "--jobs" in sys.argv:
            assert "bash" in tools
            if replies:
                delta, finish = dict(content="started"), "stop"
            else:
                args = dict(command=f"python -m http.server {Model.port} --bind 127.0.0.1",
                            background=True, description="Serve the empty fixture project")
                call = dict(index=0, id="fixture-job", type="function",
                            function=dict(name="bash", arguments=json.dumps(args)))
                delta, finish = dict(tool_calls=[call]), "tool_calls"
        elif "--output" in sys.argv:
            cap = data.get("max_tokens", data.get("max_completion_tokens"))
            Model.output_attempts += 1
            attempt = Model.output_attempts
            if "resume-low" in text:
                assert data.get("reasoning_effort") == "low", data.get("reasoning_effort")
                assert cap == 131072 and attempt == 3, (cap, attempt)
            else:
                # CodeWhale 0.10.5 maps Medium to High on the DeepSeek wire.
                assert data.get("reasoning_effort") == "high", data.get("reasoning_effort")
                if "output-retry" in text:
                    assert cap == 131072 and attempt <= 2, (cap, attempt)
                else:
                    assert "output-stop" in text and cap == 8192 and attempt == 4, (cap, attempt)
            if attempt == 3:
                delta, finish = dict(content="resumed"), "stop"
            elif attempt == 2:
                delta, finish = dict(content="recovered"), "stop"
            else:
                delta, finish = dict(reasoning_content="checking"), "length"
        elif schedules:
            assert "schedule-fixture" in text
            count = sum(m["role"] == "assistant" for m in data["messages"])
            if "approval-check" in text and not replies and count == 0:
                args = dict(code="print(42)")
                call = dict(index=0, id="schedule-code", type="function",
                            function=dict(name="code_execution", arguments=json.dumps(args)))
                delta, finish = dict(tool_calls=[call]), "tool_calls"
            else:
                delta, finish = dict(content=f"Report {count+1}"), "stop"
        elif "deny-question" in text:
            assert "bash" in tools and "read" in tools, tools
            if replies:
                assert "declined" in str(replies[-1])
                delta, finish = dict(content="declined"), "stop"
            else:
                args = dict(operation="create", name="forbidden", frequency="daily",
                            time="14:00", prompt="This task must never be created")
                call = dict(index=0, id="call-refuse", type="function",
                            function=dict(name="pilotdeck_schedule", arguments=json.dumps(args)))
                delta, finish = dict(tool_calls=[call]), "tool_calls"
        elif "beta-question" in text:
            assert "read" not in tools and "shell" not in tools
        elif "resume-question" in text:
            assert "scheduled" in text and "edit" in tools
        else:
            assert "read" in tools and "edit" not in tools and "shell" not in tools
        if studio or rewind or deliver or schedules or "--output" in sys.argv or "--jobs" in sys.argv or "deny-question" in text:
            pass
        elif "resume-question" in text:
            delta, finish = dict(content="resumed"), "stop"
        elif len(replies) == 2:
            assert "applied" in str(replies[-1])
            delta, finish = dict(content="scheduled"), "stop"
        else:
            if replies:
                assert all(v in str(replies[0]) for v in ["Alpha", "One", "Two", "synthetic-private"])
                tool = "pilotdeck_schedule"
                args = dict(operation="create", name="morning", frequency="daily",
                            time="09:00", prompt="Write a sample report")
            else:
                tool = "request_user_input"
                args = dict(questions=[
                    dict(id="first", header="One", question="Which?",
                         options=[dict(label="Alpha"), dict(label="Beta")]),
                    dict(id="second", header="Two", question="Extras?", multi_select=True,
                         allow_free_text=True, options=[dict(label="One"), dict(label="Two")])])
            call = dict(index=0, id=f"call-{len(replies)}", type="function",
                        function=dict(name=tool, arguments=json.dumps(args)))
            delta, finish = dict(tool_calls=[call]), "tool_calls"
        choice = dict(index=0, delta=delta, finish_reason=finish)
        chunk = dict(id="fixture", object="chat.completion.chunk", model="deepseek-flash",
                     created=int(time.time()), choices=[choice])
        if "--output" in sys.argv and finish == "length":
            chunk["usage"] = dict(prompt_tokens=8, completion_tokens=cap, total_tokens=cap + 8,
                                  completion_tokens_details=dict(reasoning_tokens=cap))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode())


def main():
    cli = Path(sys.argv[1]).resolve(strict=True)
    root = Path(tempfile.mkdtemp(prefix="pilotdeck-questions-"))
    (root / "isolated-questions").touch()
    (root / "project").mkdir()
    try:
        with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            url = f"http://127.0.0.1:{server.server_port}"
            env = {k: v for k, v in os.environ.items() if k.upper() in {
                "PATH", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "WINDIR", "PATHEXT", "LANG"}}
            for key in ("TMP", "TEMP", "USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA"):
                env[key] = str(root)
            env.update(CODEWHALE_HOME=str(root / "state"), DEEPSEEK_API_KEY="local-test",
                       DEEPSEEK_BASE_URL=url, CODEWHALE_TELEMETRY="0", PILOTDECK_CLI=str(cli),
                       PILOTDECK_STUB=url, PILOTDECK_WORK=str(root))
            repo = Path(__file__).resolve().parents[1]
            build = subprocess.check_output(
                ["cargo", "test", "--release", "--locked", "--no-run", "--message-format=json"],
                cwd=repo, text=True)
            exe = next(obj["executable"] for obj in map(json.loads, build.splitlines())
                       if obj.get("executable") and obj["target"]["name"] == "deckiyo")
            try:
                target = ("manage::tests::native_delivery" if "--schedules" in sys.argv
                          else "questions::tests::native_questions")
                if "--skill-scan" in sys.argv:
                    target = "hub::skill_scan::tests::native_skill_scan"
                if "--deliverables" in sys.argv:
                    target = "manage::tests::native_present"
                if "--output" in sys.argv:
                    target = "preferences::output::tests::native_output"
                if "--studio" in sys.argv:
                    target = "studio::tests::runtime_controls"
                if "--rewind" in sys.argv:
                    target = "rewind::whale::loopback::native_rewind"
                if "--jobs" in sys.argv:
                    import socket
                    with socket.socket() as sock:
                        sock.bind(("127.0.0.1", 0))
                        Model.port = sock.getsockname()[1]
                    env["PILOTDECK_JOB_PORT"] = str(Model.port)
                    target = "manage::jobs::tests::native_job"
                result = subprocess.run([exe, "--ignored", "--exact", target,
                                        "--nocapture"], env=env, cwd=root, capture_output=True)
                print((result.stdout + result.stderr).decode("utf8", "replace"), flush=True)
                if "--studio" in sys.argv and result.returncode:
                    for file in (root / "state/tasks/runtime/turns").rglob("*.json"):
                        t = json.loads(file.read_bytes())
                        print("fixture turn", t.get("status"), t.get("error"))
                if "--studio" in sys.argv and not result.returncode:
                    assert b"1 passed" in result.stdout
                if "--output" in sys.argv and not result.returncode:
                    assert Model.output_attempts == 4
                if "--rewind" in sys.argv and not result.returncode:
                    assert b"1 passed" in result.stdout and Model.rewind_attempts == 3
                return result.returncode
            finally:
                server.shutdown()
    finally:
        shutil.rmtree(root, ignore_errors=os.name == "nt")


if __name__ == "__main__":
    sys.exit(main())
