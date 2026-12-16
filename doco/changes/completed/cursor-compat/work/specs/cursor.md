# Cursor native binding target contract

## Native launch

- Cursor MUST use the installed Cursor Agent subprocess and negotiate compatible ACP v1 before creating a fresh session in the requested workspace. Missing executable, incompatible ACP and native authentication rejection MUST fail with actionable, sanitized diagnostics. Neither other agents nor external HTTP model calls can substitute.
- Native auth, trust, sandbox, approvals and policies remain authoritative. No app login flow, credential acquisition/reading/recording, policy changes, implicit workspace trust or persistent tool approval. Only [explicit workspace trust](#explicit-workspace-trust) may authorize a native trust flag. No raw RPC errors or stderr in app state. The adapter MUST NOT invoke an authentication method that can initiate login.

Acceptance: Independently launch the official Windows package under an isolated credential-free profile. Confirm version, `initialize`, authentication refusal, no browser/login, and process cleanup. Repeat the refusal through a real `e-server` subprocess and prove there is no prompt request. A separate authorized native test must demonstrate successful account discovery without moving credentials into the application.

## Explicit workspace trust

- Start normally without trust flags. Only a verified Cursor ACP v1 workspace trust rejection during fresh session creation, for the exact canonical execution directory and before dispatch, can trigger a review. A generic invalid request, foreign directory, missing authentication, timeout or uncertain delivery cannot authorize this path.
- Both terminal and Desktop must show the controller the full unambiguous directory and explain that Cursor can read files, execute code and remember trust, which can extend to subdirectories. Offer **Cancel** by default and a deliberate **Trust and send** action. Do not equate opening a project, submitting a prompt, or an ordinary tool approval with trust.
- Bind the decision to one waiting submission, its controller and generation, the launch target and the verified directory. Cancel, loss of control, retirement or a changed target cannot grant trust or send work. Keep unsent text recoverable and do not overwrite newer edits. Keep the existing source binding authoritative during handoff.
- Only an affirmative, current decision may authorize one native launch with `--trust` in the same revalidated directory after successful cleanup. Do not edit trust files, store an application grant, change native execution policy, or approve tools or MCP. After normal readiness and exact route checks, send the original submission once. A repeated rejection or uncertain dispatch cannot cause an automatic retry.

Acceptance: Exercise rejection, cancellation, stale decisions, wrong directory, scoped approval, handoff and exactly-once dispatch through the service. Check the decision in both frontends. Use a dedicated, explicitly authorized empty directory for native acceptance and verify a later ordinary launch needs no application trust switch.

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
