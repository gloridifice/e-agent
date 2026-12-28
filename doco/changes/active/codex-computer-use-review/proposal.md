<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-28T07:47:56Z completed-at=- archived-at=- -->
# codex-computer-use-review

## Purpose
Windows Computer Use requests access to an application from inside a Codex REPL call. The request names the application, not the enclosing tool or its JavaScript arguments. Treating it as an ordinary MCP tool approval rejects it before the user can decide (#29).

## Scope and acceptance
Recognize only the input-free Computer Use application form on a confirmed local Codex thread. Require the owned active turn, one live matching `cua_repl/js` call and a consistent item ID if supplied. Present the application identifier to the controller for an explicit one-time decision at every permission level, including Full access. Never infer consent from the message or risk label.

Verify both response directions through the service, rejection of ambiguous, stale, repeated or malformed requests, and unchanged ordinary MCP matching. Reuse the existing review lifecycle and native reply format; do not change the broker, sandbox, native settings or persistence. Check the installed CLI with isolated loopback where available; distinguish that evidence from live Computer Use.

## Result
Pending — not completed.
