#!/usr/bin/env python3
"""Claude 2.1.354: prompt-free resume controls and synthetic loopback retention."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Thread
from uuid import uuid4


MODEL = "claude-sonnet-4-6"
MARKERS = ("probe-old-input", "probe-old-output", "probe-new-input")
GUIDANCE = ("probe-old-guidance", "probe-new-guidance")


@contextmanager
def gateway():
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_CONNECT(self):
            self.send_error(403)

        def do_POST(self):
            size = int(self.headers.get("Content-Length", 0))
            if not self.path.startswith("/v1/messages?") and self.path != "/v1/messages":
                self.send_error(404)
                return
            if not 0 < size < 2 * 1024 * 1024:
                self.send_error(413)
                return
            body = json.loads(self.rfile.read(size))
            messages = json.dumps(body["messages"])
            guidance = json.dumps(body.get("system"))
            requests.append(
                (tuple(messages.count(marker) for marker in MARKERS),
                 tuple(guidance.count(marker) for marker in GUIDANCE))
            )
            text = MARKERS[1] if MARKERS[2] not in messages else "probe-new-output"
            events = [
                ("message_start", {"message": {
                    "id": "msg_probe_" + str(len(requests)), "type": "message",
                    "role": "assistant", "model": MODEL, "content": [], "stop_reason": None,
                    "stop_sequence": None, "usage": {"input_tokens": 8, "output_tokens": 0},
                }}),
                ("content_block_start", {"index": 0, "content_block": {"type": "text", "text": ""}}),
                ("content_block_delta", {"index": 0, "delta": {"type": "text_delta", "text": text}}),
                ("content_block_stop", {"index": 0}),
                ("message_delta", {"delta": {"stop_reason": "end_turn", "stop_sequence": None},
                                   "usage": {"output_tokens": 1}}),
                ("message_stop", {}),
            ]
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for kind, data in events:
                payload = json.dumps(dict(data, type=kind))
                self.wfile.write(f"event: {kind}\ndata: {payload}\n\n".encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}", requests
        finally:
            server.shutdown()
            thread.join()


def environment(root, url):
    env = {k: os.environ[k] for k in ("SystemRoot", "SystemDrive", "WINDIR", "ComSpec")
           if k in os.environ}
    for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "CLAUDE_CONFIG_DIR",
                "XDG_CONFIG_HOME", "XDG_DATA_HOME", "TMP", "TEMP", "TMPDIR"):
        directory = root / key
        directory.mkdir()
        env[key] = str(directory)
    env.update(ANTHROPIC_BASE_URL=url, ANTHROPIC_API_KEY="loopback-only-placeholder",
               ANTHROPIC_MODEL=MODEL, HTTP_PROXY=url, HTTPS_PROXY=url, NO_PROXY="127.0.0.1",
               CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", NO_OPEN_BROWSER="1")
    return env


def run(executable, cwd, env, args, text=None, guidance=GUIDANCE[0]):
    init = {"type": "control_request", "request_id": "probe-init",
            "request": {"subtype": "initialize", "appendSystemPrompt": guidance}}
    frames = [init]
    if text:
        frames.append({"type": "user", "uuid": str(uuid4()), "parent_tool_use_id": None,
                       "message": {"role": "user", "content": text}})
    completed = subprocess.run(
        [str(executable), "--print", "--verbose", "--input-format", "stream-json",
         "--output-format", "stream-json", "--replay-user-messages", "--safe-mode",
         "--setting-sources", "user", "--strict-mcp-config", "--disable-slash-commands",
         "--no-chrome", "--tools", "", *args],
        input="".join(json.dumps(frame) + "\n" for frame in frames),
        encoding="utf-8", capture_output=True, cwd=cwd, env=env, timeout=25,
    )
    output = [json.loads(line) for line in completed.stdout.splitlines() if line.startswith("{")]
    response = next((frame["response"] for frame in output if frame.get("type") == "control_response"
                     and frame["response"].get("request_id") == "probe-init"), {})
    result = next((frame for frame in output if frame.get("type") == "result"), {})
    return completed, output, response, result


def preinput(executable, cwd, env, session, requests, label, *, expected_missing=None):
    count = len(requests)
    completed, frames, response, _ = run(executable, cwd, env, ["--resume", session])
    assert len(requests) == count, "initialize issued a model request"
    body = response.get("response", {})
    assert isinstance(body, dict)
    init_type = response.get("subtype")
    exact = init_type == "success" and session in json.dumps(frames)
    missing = "No conversation found" in (completed.stdout + completed.stderr)
    work = {key: len(value) if isinstance(value, list) else value
            for key, value in body.items()
            if any(marker in key.lower() for marker in ("task", "background", "work"))
            and isinstance(value, (int, bool, list))}
    if expected_missing is True:
        assert completed.returncode != 0 and init_type != "success" and missing
    elif expected_missing is False:
        assert completed.returncode == 0 and init_type == "success" and not missing
    print(f"{label}: exit={completed.returncode}, init={init_type}, "
          f"state={body.get('session_state')}, work={work}, "
          f"exact-id-in-success-frames={exact}, missing-diagnostic={missing}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    exe = parser.parse_args().executable.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="e-claude-continuation-") as temporary, gateway() as (url, requests):
        root = Path(temporary).resolve()
        cwd = root / "synthetic-workspace"
        cwd.mkdir()
        env = environment(root, url)
        config = Path(env["CLAUDE_CONFIG_DIR"])
        version = subprocess.check_output([str(exe), "--version"], cwd=cwd, env=env,
                                          encoding="utf-8", timeout=10).split()[0]
        if version != "2.1.354":
            parser.error(f"this evidence probe targets 2.1.354, not {version}")
        print(f"Claude Code {version}")

        nonpersistent = str(uuid4())
        completed, _, _, result = run(exe, cwd, env,
                                      ["--no-session-persistence", "--session-id", nonpersistent],
                                      MARKERS[0])
        assert completed.returncode == 0 and result.get("session_id") == nonpersistent
        assert not list(config.rglob(f"{nonpersistent}.jsonl")), "transcript persisted with opt-out"
        preinput(exe, cwd, env, nonpersistent, requests, "opt-out target", expected_missing=True)

        session = str(uuid4())
        completed, _, _, result = run(exe, cwd, env, ["--session-id", session], MARKERS[0])
        assert completed.returncode == 0 and result.get("session_id") == session
        transcript, = config.joinpath("projects").rglob(f"{session}.jsonl")
        events = [json.loads(line) for line in transcript.read_text(encoding="utf-8").splitlines()]
        types = {event["type"] for event in events}
        print("history present; native record types: " + ", ".join(sorted(types)))
        preinput(exe, cwd, env, session, requests, "existing exact target", expected_missing=False)
        preinput(exe, cwd, env, str(uuid4()), requests, "unknown target beside existing transcript",
                 expected_missing=True)
        other_cwd = root / "other-workspace"
        other_cwd.mkdir()
        preinput(exe, other_cwd, env, session, requests, "existing target from other cwd")

        completed, _, _, result = run(exe, cwd, env, ["--resume", session], MARKERS[2], GUIDANCE[1])
        assert completed.returncode == 0 and result.get("session_id") == session
        assert [counts for counts, _ in requests] == [(1, 0, 0), (1, 0, 0), (1, 1, 1)]
        print(f"loopback (message counts, guidance counts): {requests}")
        transcript.unlink()
        preinput(exe, cwd, env, session, requests, "deleted exact target", expected_missing=True)


if __name__ == "__main__":
    main()
