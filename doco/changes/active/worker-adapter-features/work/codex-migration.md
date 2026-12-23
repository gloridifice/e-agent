# Codex adapter migration (2.2)

**Status: staged, not cut over.** `CodexFactory::open_dispatch` and
`open_dispatch_managed` service the typed ingress and emit `Operations` batches.
`RuntimeFactory::open` still services the ordered actor, candidate, side-worker
and child callers. Neither path mirrors native writes. The current service
contracts and task status are unchanged.

## Staged owners

- Checked startup and continuation remain exclusive. After verification, the
  adapter transfers buffered stdout, actual stdin and process ownership to the
  shared SDK. Live handlers use only this reader and writer. Windows cleanup
  verifies the owned Job Object is empty and the leader is reaped. Unix
  retains signal-before-reap cleanup.
- Ordinary text, targeted interrupt, steering, model read/set, ping, typed
  bare compaction, MCP inventory/reload, thread listing and bounded export
  have handlers. Unsupported slots are explicit, including withdrawal,
  extension confirmations, arbitrary commands and dynamic host-tool replies.
  A conflicting native setting cannot confirm a requested route. Export keeps
  both workspace/idle checks and bounded turn pages.
- Steering requires the correlated start response and exact initial user
  item. It then requires both the steer response and the completed user item
  with exact client ID and text, in either order. Codex 0.178.0 returns only
  `turnId` in `TurnSteerResponse`; thread scope comes from the issued frame
  and binding-qualified RPC key. A supplied conflicting thread fails closed.
  Stop targets the reserved prompt before the native ID exists and never a
  successor. The start, steer and interrupt receipts remain part of the
  settlement fence; an interrupt acknowledgement alone does not settle a turn.
- The SDK admission deadline bounds `turn/start` until the exact reply. After
  admission Codex can remain quiet without the old staged one-hour timer.
  Owned retry evidence starts a fixed five-minute episode; more retry notices
  cannot extend it. Authoritative resumed progress clears it. Correlated
  JSON-RPC pre-execution rejection codes (`-32600` through `-32602`) settle
  an otherwise unobserved start or compact attempt without invented admission,
  acceptance or idle. Ambiguous or contradictory errors retire without replay.
- The reverse owner separates request IDs from outgoing RPC IDs, publishes one
  review head at a time and keeps pending requests scoped to the exact owned
  thread, turn and item. One-way `reply_once` projects local flush and review
  closure, not native acceptance. Native resolution, item completion and turn
  end can withdraw it first. Questions validate the exact offered choices and
  allow custom text only where qualified. Cancel sends empty answers. An
  unowned or unsupported request receives an exact negative response through
  the writer (method error for auth/unknown methods). During main stop, the
  interrupt lease can queue scoped denials after commitment without waiting for
  the interrupt response. The writer skips callbacks already answered or
  withdrawn. No grant is queued through the refusal path.
- Full access reviews valid one-time command/file callbacks without requiring
  a tool label, command allowlist, in-workspace directory or earlier file
  announcement. Opaque operations use `CurrentRequestOnly` evidence and need
  current Full access again at write commitment. Supported turn-scoped grants
  echo only the qualified native permission request. No session grant, grant
  root, amendment, auth, ambiguous decision or foreign environment is accepted.
  Manual reviews and the native Automatic reviewer are preserved. The service
  broker, not the adapter, continues to choose whether to issue each decision.
- Restricted launches still verify ephemeral sandbox and MCP inventory at
  startup. Each prompt applies the verified limit regardless of launch
  permission. Restricted bindings decline escalation and questions and do not
  allow steering, compaction, live MCP management or history access.

## Stage 3 wiring

1. For managed native launches, including ordinary managed children and
   candidates, pass `LaunchPolicy::NativeDefault` to
   `open_dispatch_managed(launch, CodexPermissions)` instead of injecting the
   ordered `LivePermissions` callback. Share the in-memory effective level for
   the same permission owner across its active bindings. Refresh it after a
   successful edit using the service's configuration owner outside worker
   transitions, including detached conversations. The staged adapter rejects
   the old resolver for native launches; commit checks load only the concrete
   atomic source. For explicitly bounded launches call `open_dispatch`; do not
   attach a mutable policy that could lift the boundary.
2. Correlate approval, answer and cancel commands with the originating batch
   `Attempt`: issue `Scope::Decision(DecisionKey { owner, kind, request })` and
   target `Target::Run` for that owner. Match the approval binding and opaque
   request ID, or the question request ID and kind, before issuing a witness.
   Retain its `Revoker`. Invalidate obsolete witnesses before publishing a
   changed level, then reevaluate still-pending parent and child requests with
   fresh operation IDs and witnesses. Revoke on disconnect/takeover for the
   originating controller, timeout, stop and binding retirement; keep broker
   decisions independent of attachment. Do not transfer tokens. Keep `Failed`
   and `ReplyWritten` scoped to the decision attempt; only the matching review
   withdrawal/closure affects its pending interaction. A flush is never proof
   of acceptance, tool success or parent settlement.
3. Switch the shared actor, candidate, side-question and child consumers only
   once they submit typed targets and reduce entire batches before rescheduling.
   Route `NativeControl::Compact` with `Scope::Control`; no slash-text
   synthesis or local fallback after a native refusal or uncertain effect.
   A withdrawal refusal never rejects or retries the original steer. Retain
   the existing service safety preflights until their corresponding reducers
   are in use.
4. At the sole-writer cutover, remove the ordered Codex command loop,
   `worker/steering.rs`, legacy `WriteTicket` staging and exclusive *live*
   model/MCP/compact exchanges. Keep the checked startup/continuation,
   detached probes, workspace qualification, process/tree ownership and
   semantic projection. Do not leave staged ingress as a fallback.

## SDK follow-up

- Codex opts `Ping` and `ModelGet` into `Handler::snapshot()` with an immutable
  `LocalSnapshot` read. The ledger orders the read and publication together.
  A busy binding can report a heartbeat and its last confirmed catalog, never
  the pending selection. Snapshots cannot queue frames. Ordinary handlers for
  these slots still use the native query gate; reconciliation keeps its own fence.
- The SDK captures the exact foreground attempt at stop admission. The first
  authorized stop frame commits under the ledger lock and clears only that
  target's unexpired retry deadline. A queued stop cannot pause retry, and a
  late commitment cannot rescue an expired episode. Admission, prompt limits,
  RPC and stop clocks remain independent. No receipt or settlement is inferred.

## Remaining acceptance gaps

- Stage 3 has not wired service permission edits, controller disconnect and
  pending parent/child re-evaluation to this endpoint. No actor, queue,
  transcript, UI, hosted provider or A20 qualification is implied.

## Verification

Windows x64, Codex CLI **0.178.0**. Cargo build and test commands were scoped
with `-j 4`.

- SDK follow-up: `cargo test --locked -j 4 -p e-agent-kernel --test operation_gate -p e-agent-adapter --test dispatch -p e-adapter-codex --test dispatch_native`
  passed. Before the fix, the staged worker retired after a stop write at retry
  second 299 and refused a catalog read during settings confirmation. The kernel
  also allowed a snapshot to queue a frame. The peer now withholds the interrupt
  reply and turn end past second 300, verifies the stop fence, then releases
  both. A stale stop cannot extend the successor's retry or write another
  interrupt. The peer checks heartbeat during stop and the prior catalog during
  mutation. An SDK native `ModelGet` stays blocked during a run and writes after
  detachment. Both installed checks below passed again without account inference.
  Scoped formatting and Clippy passed with five pre-existing Codex `op_ref`
  warnings; `-D warnings` also encounters existing `e-runtime` lints.
- `cargo test --locked -j 4 -p e-adapter-codex --test dispatch_native`: real
  child/stdin/stdout, controlled peer. C1/S04/S06/S09/S11 cover both steer
  receipt orders, wrong identities and duplicates, a refused withdrawal,
  exact early stop, linked stop/steer settlement and no replay on peer loss.
  C2/S15/S20 cover owned model confirmation, an auth callback using the same
  ID as its outstanding settings RPC, MCP reload/list, export and native
  compaction. Invalid start/compact replies do not admit work or cause replay;
  the same worker accepts a later prompt. The separate restricted case checks
  recorded launch/turn policy, zero steer writes, an actual denial and no call
  to a supplied legacy resolver.
- The controlled peer also checks actual approval bytes for parent and
  ordinary child stages: opaque command/patch, command permission overlay,
  supported turn grant, revoked witness, wrong binding, opaque downgrade
  refusal and a still-pending complete review approved after upgrade. It
  declines duplicate or persistent choices, foreign environment and auth.
  It checks Automatic/Manual turn policy, invalid/free-text question refusal,
  valid answer and cancellation, and denies both outstanding calls before a
  peer that withholds the interrupt response will settle. Suppressing the
  stop writer wake made `-- stop-reviews` fail waiting for settlement; restoring
  the wake passed. Controlled Tokio time covered a quiet turn past one hour,
  successful retry recovery, and a repeated retry that did not extend its
  episode. This tests the adapter's in-memory inputs, not service publication
  timing or native acceptance of a grant.
- `node crates/adapters/e-adapter-codex/tests/loopback.mjs <dispatch_native-exe>`:
  an installed CLI, disposable `CODEX_HOME`, exact loopback-only route and no
  account inference. Two managed staged turns produced correlated admission,
  finalized answers and settlement; bare native compaction produced qualified
  completion on a third loopback request. The test executable's `installed`
  selector separately verified Native and ReadOnly startup, local model reads
  and shutdown in an empty disposable home. Installed steering, actual
  sandboxed tool execution and native approval callbacks are still unverified.
- `cargo test --locked -j 4 -p e-agent --test codex_native -- permissions`
  passed on the unchanged service path, as did `shared-steering` and
  `shared-routes`. Scoped adapter Clippy, workspace formatting and
  `git diff --check` passed. `doco check worker-adapter-features` remains a
  change-package check, not a sign-off on stages 2–4.
