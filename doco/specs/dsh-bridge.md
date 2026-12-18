# DSH bridge contracts

## Composition and lifecycle

- `bridge/` is the sole production Node.js source. `index.js` owns composition/socket wiring; focused modules own dispatch, connection, history, session, prompt, model, command, question, skill, trimming, and frame behavior.
- All host side effects MUST use DSH effect ownership. Detach MUST remove listeners, abort work, revoke approvals, and close or retain the socket according to the requested transition.
- Any handler using a connection after `await` MUST verify that the captured connection is still current and registered.
- Async outcomes MUST retain session/connection identity and MUST NOT leak into a replacement session.

## Framing and history

- `bridge/protocol-contract.json` is the only hand-written source for DSH protocol version, limits, rosters, and payload shapes.
- Every outgoing frame MUST pass bounded encoding. Snapshot/history pages keep the newest fitting suffix and report truncation; a singular oversized frame becomes a bounded `frame-too-large` error.
- Active history reads in-memory events. Cold history may read persistence, but stale/aborted reads MUST NOT update or send.
- Read tool results are stripped. Other tool output is tail-bounded, including nested dispatch text. When rich tool result metadata exceeds its budget, retain bounded mutation target paths rather than a serialized payload excerpt. Unknown events with surface metadata retain only bounded identity/surface fields.

## Session and prompt routing

- Create and cold resume MUST install model selection and the recorded preset before attachment. New sessions MUST claim the workspace resolved from the chosen cwd.
- Cwd priority is validated client cwd, then current session header cwd, then process cwd. Reused connections retain client cwd.
- Text/image prompt order MUST be preserved. Image admission uses the host session prompt API; rejection MUST NOT synthesize durable attachments or inject encoded bytes through text queues.
- ASAP admission and clear are serialized per connection and acknowledge the latest authoritative queue snapshot.

### Shared ordinary input

- The shared client requires the exact [wire version](wire-protocol.md#version-and-limits). `shared-input` uses a positive, increasing safe-integer request ID on the socket attachment and names the current native session. It is separate from legacy `input`. A stale, duplicate, or wrong-session request MUST NOT submit to the host.
- `welcome` advertises native admission and native settlement separately. Missing flags mean unavailable; settlement without admission is incompatible. `input-admitted` requires observation of the exact native message entering the live inbox. `input-settled` requires a host terminal fence for that same message and all work it owns, after its final events, and MUST NOT be emitted as an assertion of success. The client accepts it only after admission and only for the exact request, session and native message ID. Ordinary session status remains a separate eligibility guard.
- The tested DSH host supports inbox admission via the identified `agent/inbox/inserted` event, but does not expose whole-operation settlement for an ordinary follow-up. The production bridge therefore admits at most one shared attempt per attachment and does not advertise or emit settlement. HTTP/transport receipts, matching echo text, a `turn/end`, drained inbox or `whenIdle()` cannot replace either missing fence. Disconnect and evidence timeout leave unresolved work unreplayed.

- The shared WebSocket adapter can present a one-time `approval` only in the open turn following admission, when its call ID and tool name identify a live tool with complete reviewable arguments. A Code Mode subcall also requires its live `run_code` parent and matching root. Ending an ancestor retires its descendants. A completed turn cannot acquire new approvals even if settlement remains unconfirmed. Retain those arguments and the host's reason for review. Only [full access](runtime-and-adapters.md#interactive-launch-permissions) can grant this correlated one-time tool action without a controller. Never automate an uncorrelated host request. Decline missing or unreviewable calls. The bridge resolves an answer once and sends `approval-withdrawn` on host abort. Withdrawal, tool completion or turn end retires the corresponding reviews before another decision can target them. A tool decision is not evidence of input settlement.

## Commands and host services

- Effective commands, skills, models, questions, and login data come through their owning host services. Missing optional services fail through bounded user-visible errors rather than hanging.
- Direct command executions own abort controllers and return typed results. Interrupt aborts active commands and the agent turn.
- Question relay MUST acquire optional API proxy services lazily and clean up across service reloads.
- Model selection MUST mutate local state only after host confirmation and MUST preserve submission order with dependent prompts. An attached `ping` MUST serialize behind prior model controls and refresh the model and current host/inbox status before `pong`; the adapter correlates this fence per socket/session without new wire fields. Detached refreshes MUST NOT publish into replacement sessions.
- Direct command outcomes MUST be preceded by current host status, treating native inbox work as busy, so a no-run result cannot release a route using a pre-dispatch idle snapshot.

## Deployment

- `tools/sync-release-assets.mjs` mirrors production bridge files into `crates/e-server/assets/bridge`. Checkout and packaged builds MUST consume equivalent inputs, and check mode MUST reject missing, stale, or extra files.
- Compatibility-sensitive bridge changes require deployment, DSH restart, and the deployed-copy verification gate; source-only tests are insufficient.
