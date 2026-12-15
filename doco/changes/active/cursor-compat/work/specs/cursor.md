# Cursor native binding target contract

## Native launch

- Cursor MUST use the installed Cursor Agent subprocess and negotiate compatible ACP v1 before creating a fresh session in the requested workspace. Missing executable, incompatible ACP and native authentication rejection MUST fail with actionable, sanitized diagnostics. Neither other agents nor external HTTP model calls can substitute.
- Native auth, trust, sandbox, approvals and policies remain authoritative. No app login flow, credential acquisition/reading/recording, policy changes, trusted-workspace flags or persistent approval. No raw RPC errors or stderr in app state. The adapter MUST NOT invoke an authentication method that can initiate login.

Acceptance: Independently launch the official Windows package under an isolated credential-free profile. Confirm version, `initialize`, authentication refusal, no browser/login, and process cleanup. Repeat the refusal through a real `e-server` subprocess and prove there is no prompt request. A separate authorized native test must demonstrate successful account discovery without moving credentials into the application.

## Owned runs

- One binding owns one native session and at most one prompt. Only a correlated native response and absence of unresolved work can confirm settlement. Interrupted, malformed, timed-out, or disconnected work is not automatically repeated. Correlation must survive stale calls and route changes.
- Terminal and Desktop show incremental public assistant text and finalized segments, and typed summaries of supported tool activity. Unknown extension payloads, private reasoning and raw tool payloads do not get transferred wholesale. Review approval is possible only for a complete, safe, current action with one exact one-time option; deny and withdrawal never imply approval. Unsupported client methods and incomplete requests fail closed.
- Interrupt sends a native cancellation notification once and holds any subsequent work until owned settlement. If cleanup or native settlement is unverifiable, expose the hold and use explicit recovery rather than assume completion or replay. Shutdown cleans up an owned process tree independently of event backpressure.

Acceptance: A real service and hermetic peer exercise two contextual turns on the same session, text/tool ordering, stale-session updates, approved and denied single-use reviews, unsupported operations, and a delayed cancellation with queued input. Verify the prompt count and native process retirement. Separately repeat supported text, tool, approval and cancellation checks against authorized official Cursor.

## Shared ownership

- Cursor appears as `Cursor` / `cursor`, selected via `e cursor`, `--agent cursor` and native frontend pickers without changing defaults. Detached read/list/open do not create or attach native sessions. All Desktop conversation work goes through the shared service.
- A native catalog reports only supported exact routes. Live model confirmation, not account claims, cache, or GUI state, gates exact routed sends. No route substitution. Persist only bounded normalized choices; cached metadata is advisory. Native defaults remain usable when no exact model directory is available.
- The lease, binding epoch, queue, replay, history and handoff remain service-owned. Leaving or reopening uses bounded finalized application history, never Cursor native resume. Managed delegation, questions, app MCP management, host callbacks and native export or branches remain unsupported.

Acceptance: In isolated state, persist and reopen a Cursor conversation without another native dispatch; reopen or switch and confirm fresh binding and single authorized prompt. Verify both pickers, history/model identity, old catalog preservation and compatibility gates. No Cursor support is implied by another reserved backend name.
