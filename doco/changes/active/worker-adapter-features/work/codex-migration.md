# Codex adapter migration (2.2)

**Status: partial; do not switch production callers.** The stage-2 entry point is
`CodexFactory::open_dispatch`. It has its own typed ingress and emits operation
batches. `RuntimeFactory::open` still services the ordered actor, side workers,
and managed children. Neither worker mirrors or forwards native writes to the
other. This work does not change current service contracts or close task 2.2.

## Independent work delivered

The new entry point validates and caches one immutable Codex manifest before
launch. It uses the existing checked native startup/resume, then transfers
buffered stdout, actual stdin, and process ownership to the shared dispatch
`Driver`. The live reader distinguishes method-less RPC replies, native
notifications and reverse calls; live features never call the exclusive reader.
Windows teardown now verifies that the owned Job Object is empty after stopping
it and awaiting the leader. Unix retains the existing signal-before-reap proof.

- Ordinary text, targeted interruption, steering, model get/set, ping, typed
  bare compaction, MCP inventory/reload, session listing and bounded history
  export have real handlers. Model selection requires the requested settings
  observation and correlated RPC acknowledgment. The control and history
  workflows use serialized SDK exchanges and retain their native readbacks.
- Steering waits for admission and the exact initial user item. It requires its
  own scoped RPC acknowledgment and completed user item with exact client ID
  and text; both arrival orders work. The native 0.178.0 `TurnSteerResponse`
  carries only `turnId`. The expected thread is part of the issued frame and
  binding-qualified RPC key; a supplied conflicting thread fails closed.
  Withdrawal is explicitly unsupported and cannot terminate the original steer.
- Early stop targets the reserved prompt, not the next native turn. Interrupt
  acknowledgment is not settlement. A stop with outstanding steering can
  publish matched turn settlement and unresolved steering in one ordered batch.
- Separate restricted startup verifies its ephemeral sandbox and MCP inventory;
  per-turn read-only policy is applied even with a broader launch permission.
  It refuses steering, compaction, live MCP management and history access.
- The still-serviced permission path retains the broker. For Full access it can
  now pass an otherwise opaque, valid one-time command or file callback to that
  broker without inferring an operation from its name or requiring an earlier
  patch announcement. Unknown command kinds require Codex's explicit, unique
  `accept` decision. The adapter rechecks Full before writing those grants. It
  does not accept a session grant, root grant, authentication request, remote
  environment or ambiguous decision. It also recognizes the `environmentId`
  field on supported turn grants when the local environment was verified.
  Complete reviews under Manual/Automatic and native reviewer selection keep
  their existing paths. Unknown *methods* without qualified response semantics
  are not treated as tool approval APIs.

## Blocked: reverse writes, live policy and foreground lifetimes

The design assumes a native reducer can schedule a scoped reverse reply through
the actual writer and that acknowledged long-running work can retain its
operation identity without a fixed request deadline. The stage-1 interfaces do
not provide those facilities:

| Assumption | Observed baseline (`dc7ad53a`) | Affected work and proposal |
| --- | --- | --- |
| The worker can answer a native ask/decline independent of actor ingress, including during stop. | Only a host submission allocates a lease and frame. `Incoming::Reverse` can propose `Open`, `Close` or facts, not a native reply. `OperationGate::reserve`/`writable` block answers during stop and stop clears open decisions. `OpLease::exchange` waits for `Prove`; Codex JSON-RPC replies to server requests have no response of their own. `serverRequest/resolved` carries only thread/request identity; removal can also happen without an accepted client decision. | All reverse decisions and questions on the new binding are blocked, not just auto-approval. The staged entry retires on a reverse frame without sending an answer. Do not equate transport commitment or callback retirement with accepted approval. Add bounded worker-owned callback reply admission (including stop-owned refusals), exact request and policy fencing at commitment, and a distinct accounting model for one-way native replies. Pending design-owner review. |
| Live permission checks inside the writer commit transition are local, bounded reads. | `e-server/src/permissions/registry.rs` injects `LivePermissions` backed by `permissions::current`, which reads and parses configuration synchronously. Calling it from `Protocol::permitted` or `OpLease::transition` would hold the SDK ledger across filesystem I/O. A one-time snapshot cannot enforce a later downgrade. | Managed `Native` dispatch launches are explicitly refused before spawning. Explicitly restricted launches do not consult the live resolver. Stage 3 needs a service-owned I/O-free effective-level source and commit-time revocation or versioning, also applied to pending parent/child decisions. The ordered paths still read live settings in their existing owner, outside SDK transitions. |
| A long-lived prompt lease has distinct admission, retry and stop clocks. | `Ledger` combines fixed ingress and step deadlines; `Prove` disarms the step deadline only. The live adapter cannot remove the ingress deadline on admission or schedule the existing bounded native retry episode independently. | The staged prompt has a one-hour outer bound and a separate 30-second RPC step; it is not equivalent to legacy quiet-turn/retry behavior. Retry state is not fully projected by the staged worker. Add lifecycle deadline transitions and move the native retry epoch before cutover. |
| An authoritative foreground rejection can close an attempt without pretending input ran. | After a committed write, `finish` calls `gate.release`; foreground and compaction releases require a positive settlement candidate. The existing candidates do not describe an acknowledged pre-admission rejection. | The staged driver retires conservatively on native start/compact rejection, without replay or local compaction fallback. Add a definitive native rejection settlement and corresponding actor reduction. Keep acknowledged and possibly-written outcomes distinct. |

No shared SDK, server, task-list or current-spec edit is included. The staged
reverse slots and readiness disclosures are not an intentional product opt-out.
Native requalification and the dependent service work remain open.

## Verification

Windows x64, controlled peers and installed Codex CLI **0.178.0**. All Cargo
commands were scoped and built with `-j 4`.

- `cargo test --locked -j 4 -p e-adapter-codex --test dispatch_native` exercises
  the public staged factory over a real app-server child/stdin/stdout with a
  deterministic peer. C1/S04/S06/S09/S11: zero steer writes before readiness;
  wrong thread/turn user-item notifications; both receipt orders and duplicated
  receipts; keyed withdrawal refusal without losing the live steer; exact
  early-stop targeting; no idle until matched completion; two outstanding stop
  and steer replies; no replay after peer loss; successful later ordinary input.
  C2: owned model selection, conflicting settings retirement, heartbeat, model
  read, positive MCP inventory and reload, thread list, export idle checks, and
  bare compaction acknowledgment separated from native completion. The
  restricted case checks recorded start/turn policy, no live resolver invocation
  and zero steer writes. The staged reverse negative checks retirement without
  an authentication answer.
  Removing the linked-stop wait for both replies made the fixture fail at the
  early `SteerUnresolved` assertion; reinstating it passed.
- The same peer drives the ordered permission path through arbitrary commands,
  opaque requests, an opaque file callback, a supported turn grant, a downgrade
  before writing an opaque grant, and refusal of repeated or persistent choices,
  remote environments and auth. It checks reply bytes, not just declared support.
- `cargo test --locked -j 4 -p e-agent --test codex_native -- permissions`
  exercises the actual legacy service broker for a detached parent and ordinary
  managed child, including opaque one-time `accept` versus `acceptForSession`.
  `shared-steering` and `shared-routes` protect the untouched ordered receiver.
  Staged policy changes and service batching are not proven by these runs.
- The `dispatch_native` binary's `installed` selector with an empty disposable
  `CODEX_HOME` observed native and bounded read-only startup, a live model
  snapshot and verified shutdown. It sent no model prompt. Native provider
  steering/compaction, actual sandboxed execution and live approval callbacks,
  service queue/transcript reduction, frontend acceptance and A20 measurements
  remain unverified. Neither a controlled peer nor schema inspection qualifies
  those outcomes.
- Scoped adapter Clippy, workspace formatting check, `git diff --check`, and
  `doco check worker-adapter-features` passed. The Doco checker still reports
  the unfinished stage 2–4 tasks, as expected.

## Stage 3 handoff

After the blockers are resolved, finish the Codex reverse owners and replay
C1/C2 plus coordinated permission edits (including pending parent and child
requests, disconnect, downgrade before commit and explicit sandbox negatives).
Switch the service's Codex composition and its consumers (shared actor,
candidate, side question and delegated child) only after they can submit typed
targets, hold scoped authorizations, and reduce whole `Operations` batches
before rescheduling. Route native compaction as `NativeControl::Compact` with
`Scope::Control`; do not synthesize slash text or select a local fallback on
native refusal or uncertainty. Treat withdrawal refusal as the attempt's own
result, never a rejection or retry of the original steer.

Once no ordered Codex receiver remains, make the dispatch endpoint the sole
factory path. Remove the ordered `Actor` command loop, exclusive live model/MCP
and compact exchanges, `worker/steering.rs` and legacy `WriteTicket` staging
from Codex `Wire`. Retain the checked startup/continuation, detached probes,
workspace verification, process/tree supervision, semantic projection and the
broader one-time approval qualification. Do not connect both writers, remove
service safety preflights early, or keep the staged entry as a fallback.
