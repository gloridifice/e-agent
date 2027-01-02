#!/usr/bin/env python3
"""Check Claude Code resume evidence using disposable synthetic sessions and loopback."""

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
LAST_MARKERS = ("probe-new-output", "probe-last-input", "probe-last-output")


@contextmanager
def gateway():
    requests = []
    provider_calls = []
    later_context = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_CONNECT(self):
            self.send_error(403)

        def do_POST(self):
            size = int(self.headers.get("Content-Length", 0))
            route = self.path.split("?", 1)[0]
            if route not in {"/v1/messages", "/v1/messages/count_tokens"}:
                self.send_error(404)
                return
            if not 0 < size < 2 * 1024 * 1024:
                self.send_error(413)
                return
            raw = self.rfile.read(size)
            provider_calls.append(route)
            if route == "/v1/messages/count_tokens":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"input_tokens":8}')
                return
            body = json.loads(raw)
            messages = json.dumps(body["messages"])
            guidance = json.dumps(body.get("system"))
            reference_count = messages.count("<historical-reference>")
            if reference_count:
                assert reference_count == 1
                reference = messages.split("<historical-reference>", 1)[1]
                reference, close, _ = reference.partition("</historical-reference>")
                assert close and all(marker in reference for marker in MARKERS[:2])
                assert MARKERS[2] not in reference
            requests.append((tuple(messages.count(marker) for marker in MARKERS),
                             tuple(guidance.count(marker) for marker in GUIDANCE), reference_count))
            if LAST_MARKERS[1] in messages:
                later_context.append(tuple(messages.count(marker) for marker in LAST_MARKERS))
                text = LAST_MARKERS[2]
            else:
                text = MARKERS[1] if MARKERS[2] not in messages else LAST_MARKERS[0]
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
            yield f"http://127.0.0.1:{server.server_port}", requests, provider_calls, later_context
        finally:
            server.shutdown()
            thread.join()


def environment(root, url, git_bash):
    env = {k: os.environ[k] for k in ("SystemRoot", "SystemDrive", "WINDIR", "ComSpec")
           if k in os.environ}
    for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "CLAUDE_CONFIG_DIR",
                "XDG_CONFIG_HOME", "XDG_DATA_HOME", "TMP", "TEMP", "TMPDIR"):
        directory = root / key
        directory.mkdir()
        env[key] = str(directory)
    env.update(ANTHROPIC_BASE_URL=url, ANTHROPIC_API_KEY="loopback-only-placeholder",
               ANTHROPIC_MODEL=MODEL, HTTP_PROXY=url, HTTPS_PROXY=url, NO_PROXY="127.0.0.1",
               CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", DISABLE_AUTOUPDATER="1",
               NO_OPEN_BROWSER="1")
    if git_bash:
        env["CLAUDE_CODE_GIT_BASH_PATH"] = str(git_bash)
    return env


def run(executable, cwd, env, args, text=None, guidance=GUIDANCE[0]):
    def control(subtype, **fields):
        return {"type": "control_request", "request_id": subtype,
                "request": {"subtype": subtype, **fields}}

    frames = [control("initialize", appendSystemPrompt=guidance)]
    if text is None:
        # get_context_usage can call the provider on a populated session.
        frames.extend((control("get_settings"), control("mcp_status")))
    else:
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
    responses = {frame["response"]["request_id"]: frame["response"]
                 for frame in output if frame.get("type") == "control_response"}
    result = next((frame for frame in output if frame.get("type") == "result"), {})
    return completed, output, responses, result


def strings(value):
    if isinstance(value, dict):
        for child in value.values():
            yield from strings(child)
    elif isinstance(value, list):
        for child in value:
            yield from strings(child)
    elif isinstance(value, str):
        yield value


def preinput(executable, cwd, env, session, provider_calls, label, *, expected_missing, state=None):
    count = len(provider_calls)
    completed, frames, responses, _ = run(executable, cwd, env, ["--resume", session],
                                          guidance=GUIDANCE[1])
    assert len(provider_calls) == count, "prompt-free controls contacted the model endpoint"
    init = responses.get("initialize", {})
    missing = "No conversation found" in (completed.stdout + completed.stderr)
    if expected_missing:
        assert completed.returncode != 0 and init.get("subtype") != "success" and missing, label
        print(f"{label}: rejected before input (missing conversation)")
        return
    assert completed.returncode == 0 and not missing, label
    assert set(responses) == {"initialize", "get_settings", "mcp_status"}, label
    assert all(response["subtype"] == "success" for response in responses.values()), label
    assert init["response"].get("session_state") == state, label
    assert all(frame.get("type") == "control_response" for frame in frames), label
    evidence = list(strings(frames))
    assert not any(session in value for value in evidence), "pre-input frames now expose the UUID"
    assert not any(GUIDANCE[1] in value for value in evidence), "inspect new guidance evidence"
    print(f"{label}: controls succeeded; state={state or 'unreported'}; no target UUID "
          "or effective guidance evidence in stream-json alone")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--git-bash", type=Path, help="absolute path to Git for Windows bash.exe")
    tests = parser.add_mutually_exclusive_group()
    tests.add_argument("--service-test", type=Path, metavar="CLAUDE_NATIVE_EXE",
                       help="run the built claude_native cold service check instead of the SDK probe")
    tests.add_argument("--adapter-test", type=Path, metavar="CONTINUATION_TEST_EXE",
                       help="run the built Rust adapter integration test instead of the SDK probe")
    args = parser.parse_args()
    exe = args.executable.resolve(strict=True)
    git_bash = args.git_bash.resolve(strict=True) if args.git_bash else None
    with (tempfile.TemporaryDirectory(prefix="e-claude-continuation-") as temporary,
          gateway() as (url, requests, provider_calls, later_context)):
        root = Path(temporary).resolve()
        cwd = root / "synthetic-workspace"
        cwd.mkdir()
        env = environment(root, url, git_bash)
        config = Path(env["CLAUDE_CONFIG_DIR"])
        version = subprocess.check_output([str(exe), "--version"], cwd=cwd, env=env,
                                          encoding="utf-8", timeout=10).split()[0]
        if version not in {"2.1.185", "2.1.354"}:
            parser.error(f"this evidence probe targets 2.1.185 or 2.1.354, not {version}")
        state = "idle" if version == "2.1.354" else None
        print(f"Claude Code {version}", flush=True)
        if args.service_test or args.adapter_test:
            if version != "2.1.185":
                parser.error("only 2.1.185 is qualified for cold restoration tests")
            if args.service_test:
                fixture = args.service_test.resolve(strict=True)
                command = [str(fixture), "--real-claude-cold", str(exe)]
                guidance = (0, 0)
            else:
                fixture = args.adapter_test.resolve(strict=True)
                env["EAGENT_CLAUDE_LOOPBACK_EXE"] = str(exe)
                command = [str(fixture), "--ignored", "--nocapture"]
                guidance = (1, 0)
            subprocess.run(command, cwd=cwd, env=env, check=True, timeout=165)
            expected = [((1, 0, 0), guidance, 0), ((1, 1, 1), guidance, 0)]
            if args.service_test:
                expected.append(((1, 1, 1), guidance, 0))
                assert later_context == [(1, 1, 0)], later_context
            assert requests == expected, requests
            assert provider_calls == ["/v1/messages"] * len(expected), provider_calls
            print(f"cold loopback (message counts, guidance counts, references): {requests}")
            return

        nonpersistent = str(uuid4())
        completed, _, _, result = run(exe, cwd, env,
                                      ["--no-session-persistence", "--session-id", nonpersistent],
                                      MARKERS[0])
        assert completed.returncode == 0 and not result["is_error"]
        assert result["session_id"] == nonpersistent
        assert not list(config.rglob(f"{nonpersistent}.jsonl")), "transcript persisted with opt-out"
        preinput(exe, cwd, env, nonpersistent, provider_calls, "opt-out target", expected_missing=True)

        session = str(uuid4())
        completed, _, _, result = run(exe, cwd, env, ["--session-id", session], MARKERS[0])
        assert completed.returncode == 0 and not result["is_error"]
        assert result["session_id"] == session
        transcript, = config.joinpath("projects").rglob(f"{session}.jsonl")
        events = [json.loads(line) for line in transcript.read_text(encoding="utf-8").splitlines()]
        types = {event["type"] for event in events}
        print("history present; native record types: " + ", ".join(sorted(types)))
        preinput(exe, cwd, env, session, provider_calls, "existing exact target",
                 expected_missing=False, state=state)
        preinput(exe, cwd, env, str(uuid4()), provider_calls, "unknown target beside existing transcript",
                 expected_missing=True)
        other_cwd = root / "other-workspace"
        other_cwd.mkdir()
        preinput(exe, other_cwd, env, session, provider_calls, "existing target from other cwd",
                 expected_missing=version == "2.1.185", state=state)

        fresh = str(uuid4())
        completed, _, _, result = run(exe, cwd, env,
                                      ["--no-session-persistence", "--session-id", fresh],
                                      MARKERS[2], GUIDANCE[1])
        assert completed.returncode == 0 and not result["is_error"]
        assert result["session_id"] == fresh
        completed, _, _, result = run(exe, cwd, env, ["--resume", session], MARKERS[2], GUIDANCE[1])
        assert completed.returncode == 0 and not result["is_error"]
        assert result["session_id"] == session
        resumed_guidance = (1, 0) if version == "2.1.354" else (0, 1)
        assert requests == [((1, 0, 0), (1, 0), 0), ((1, 0, 0), (1, 0), 0),
                            ((0, 0, 1), (0, 1), 0), ((1, 1, 1), resumed_guidance, 0)], requests
        print(f"loopback (old input/answer, new input; old/new guidance; references): {requests}")
        transcript.unlink()
        preinput(exe, cwd, env, session, provider_calls, "deleted exact target", expected_missing=True)


if __name__ == "__main__":
    main()
