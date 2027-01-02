"""Probe only a newly created ACP conversation in a disposable workspace.

Uses the already signed-in CLI without changing settings, workspace trust or
credentials. By default sends no prompts. The live options permit at most
one or two hosted turns on a low-cost model reported by `agy models`.
This tests native replay and delivery, not shared-service qualification.
"""

import argparse
import json
import queue
import subprocess
import tempfile
import threading
import time
from pathlib import Path


class Acp:
    def __init__(self, exe, cwd):
        self.child = subprocess.Popen(
            [str(exe), "acp"], cwd=cwd, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, encoding="utf-8",
        )
        self.inbox = queue.Queue(maxsize=16)
        self.seq = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            while line := self.child.stdout.readline(1_048_577):
                if len(line) > 1_048_576:
                    break
                self.inbox.put(json.loads(line), timeout=2)
        except (ValueError, OSError, queue.Full):
            return
        finally:
            try:
                self.inbox.put(None, timeout=2)
            except queue.Full:
                pass

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.child.stdin.close()
        except BrokenPipeError:
            pass
        try:
            self.child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            # Only the ACP process started by this probe, never a shared daemon.
            self.child.kill()
            self.child.wait(timeout=10)
        self.child.stdout.close()

    def send(self, payload):
        self.child.stdin.write(json.dumps({"jsonrpc": "2.0", **payload}) + "\n")
        self.child.stdin.flush()

    def call(self, method, params, limit=15):
        self.seq += 1
        self.send({"id": self.seq, "method": method, "params": params})
        updates = []
        deadline = time.monotonic() + limit
        for _ in range(1024):
            try:
                frame = self.inbox.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty as error:
                raise RuntimeError(f"ACP {method} timed out") from error
            if frame is None:
                raise RuntimeError(f"ACP stream ended during {method}")
            if "method" not in frame:
                if frame.get("id") == self.seq:
                    return frame.get("result"), frame.get("error"), updates
                raise RuntimeError("Unowned ACP reply")
            if "id" in frame:
                if frame["method"] == "session/request_permission":
                    self.send({"id": frame["id"], "result": {"outcome": {"outcome": "cancelled"}}})
                else:
                    self.send({"id": frame["id"], "error": {"code": -32601, "message": "No handler"}})
                updates.append({"reverse": frame["method"]})
            elif frame["method"] == "session/update":
                owner = frame["params"].get("sessionId")
                if owner == params.get("sessionId"):
                    updates.append(frame["params"]["update"])
        raise RuntimeError(f"ACP {method} exceeded the probe frame limit")

    def initialize(self):
        initialized = self.require("initialize", {
            "protocolVersion": 1,
            "clientInfo": {"name": "eagent", "version": "0.1.0"},
            "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
        })
        caps = initialized.get("agentCapabilities", {})
        print("initialize", "protocol", initialized.get("protocolVersion"),
              "load", caps.get("loadSession"), "session capabilities",
              sorted(caps.get("sessionCapabilities", {})), flush=True)
        return caps

    def require(self, method, params):
        result, error, _ = self.call(method, params)
        if error is not None:
            raise RuntimeError(f"{method} refused: {error.get('code')}")
        return result


def show_list(acp, cwd, session):
    result, error, updates = acp.call("session/list", {"cwd": str(cwd)})
    exact = [entry for entry in (result or {}).get("sessions", []) if entry.get("sessionId") == session]
    print("list", "exact matches", len(exact), "record fields", [sorted(row) for row in exact],
          "more pages", bool((result or {}).get("nextCursor")), "error", error and error.get("code"),
          "updates", len(updates), flush=True)


def set_model(acp, session, model, result):
    models = result["models"]
    if model not in {m["modelId"] for m in models["availableModels"]}:
        raise RuntimeError("Requested low-cost ACP route was not advertised")
    if models["currentModelId"] != model:
        reply = acp.require("session/set_model", {"sessionId": session, "modelId": model})
        assert reply in (None, {}), "Unexpected set_model acknowledgement"
    print("route", model, flush=True)


def show_updates(result, updates, session, prompt=None):
    summary = {k: result[k] for k in ("sessionId", "stopReason", "usage") if k in (result or {})}
    output = []
    for u in updates:
        kind = u.get("sessionUpdate", u.get("reverse"))
        # Only print content of our own newly created probe conversation.
        if kind in ("user_message_chunk", "agent_message_chunk"):
            output.append((kind, u.get("content", {}).get("text"), sorted(u)))
        else:
            output.append((kind, sorted(u)))
    print("session", session, "receipt", summary, "updates", output, "sent", prompt, flush=True)


def turn(acp, session, prompt):
    result, error, updates = acp.call("session/prompt", {
        "sessionId": session, "prompt": [{"type": "text", "text": prompt}],
    }, 90)
    show_updates(result, updates, session, prompt)
    if error or (result or {}).get("stopReason") != "end_turn":
        raise RuntimeError(f"prompt did not finish: {error and error.get('code')}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    live = parser.add_mutually_exclusive_group()
    live.add_argument("--one-turn", metavar="LOW_COST_MODEL")
    live.add_argument("--two-turns", metavar="LOW_COST_MODEL")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    model = args.one_turn or args.two_turns
    with tempfile.TemporaryDirectory(prefix="e-agy-restore-") as root:
        cwd = Path(root).resolve()
        params = {"cwd": str(cwd), "mcpServers": []}
        if model:
            models = subprocess.run([str(exe), "models"], cwd=cwd, stdin=subprocess.DEVNULL,
                                    capture_output=True, text=True, timeout=20, check=True)
            assert model.endswith("-low") and model in {
                line.split("\t", 1)[0] for line in models.stdout.splitlines()
            }
        with Acp(exe, cwd) as fresh:
            caps = fresh.initialize()
            result = fresh.require("session/new", params)
            session = result["sessionId"]
            print("new", session, "metadata keys", sorted(result), flush=True)
            show_list(fresh, cwd, session)
            if model:
                set_model(fresh, session, model, result)
                turn(fresh, session, "Do not use tools. Reply exactly: LANTERN-COPPER-326. This is a conversation test.")
                show_list(fresh, cwd, session)
                with Acp(exe, cwd) as observer:
                    observer.initialize()
                    show_list(observer, cwd, session)
        if not caps.get("loadSession"):
            raise RuntimeError("No full-replay session/load capability")
        with Acp(exe, cwd) as restore:
            restore.initialize()
            show_list(restore, cwd, session)
            result, error, updates = restore.call("session/load", {**params, "sessionId": session})
            show_updates(result, updates, session)
            if error is not None:
                raise RuntimeError(f"session/load refused: {error.get('code')}")
            show_list(restore, cwd, session)
            if args.two_turns:
                replayed = "".join(u.get("content", {}).get("text", "") for u in updates
                                   if u.get("sessionUpdate") == "agent_message_chunk")
                assert replayed == "LANTERN-COPPER-326", "Old reply absent in exact native replay"
                assert (result or {}).get("sessionId", session) == session
                set_model(restore, session, args.two_turns, result)
                turn(restore, session, "Do not use tools. Repeat your immediately preceding reply, then append / SECOND.")
                show_list(restore, cwd, session)
            # A second attachment without inference distinguishes replay from a writer fence.
            with Acp(exe, cwd) as observer:
                observer.initialize()
                second, refusal, replay = observer.call("session/load", {**params, "sessionId": session})
                print("concurrent load", "same ID", (second or {}).get("sessionId") == session,
                      "replay updates", len(replay), "error", refusal and refusal.get("code"), flush=True)


if __name__ == "__main__":
    main()
