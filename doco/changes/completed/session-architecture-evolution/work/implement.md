# Implementation design

## 1. Baseline and goals

Planning baseline: `bb70010`, including desktop history prefetch and picker focus restoration. At creation there were no uncommitted implementation changes in the audit checkout. Recheck the executing checkout before changing a boundary. The following are production entry points, not proposed APIs:

| Boundary | Current behavior and source |
|---|---|
| Local protocol | [shared_session.rs](../../../../../crates/e-runtime/src/shared_session.rs) defines messages and cursors. [local_ipc.rs](../../../../../crates/e-runtime/src/local_ipc.rs) negotiates a matching version; the frame reader preserves partial input across canceled waits. |
| Clients | [shared_frontend.rs](../../../../../crates/e-agent/src/shared_frontend.rs) `attach_timed`, `install_reconnect`, `inbound`, `request_with_shell` and [live.rs](../../../../../crates/e-desktop/src/live.rs) `subscribe`, `Client::attach`, `listen`, `command`, `inbound` implement overlapping checks. Terminal rejects duplicate singleton snapshot sections; desktop checks the resume history cursor as well as stream position. Desktop combines several wire pages into a display batch. |
| Service | [actor.rs](../../../../../crates/e-server/src/shared_session/actor.rs) serializes events, joins, replay, native ownership and post-event progression. The `routes`, `submissions`, `controls`, `records`, `mcp` and `tasks` submodules mostly extend `Actor`. `Starting` and `Switching` collect similar readiness facts. [lifecycle.rs](../../../../../crates/e-runtime/src/lifecycle.rs) already defines `Capabilities` and `Support`. |
| Records | [tool_activity.rs](../../../../../crates/e-server/src/live_transcript/tool_activity.rs) formats outcomes. `live_transcript::finalized_content` and `delegation::child::history_content` also produce summaries. `actor::page` sends `HistoryFact`; terminal `history_tool_state` parses a suffix. Desktop project deletion matches `Error::Conflict` prose. [db.rs](../../../../../crates/e-server/src/storage/db.rs) owns migrations, record pages and branch copies. |
| Views | [TimelineModel](../../../../../crates/e-tui/src/projection/mod.rs) already owns terminal projection and stable display IDs. Desktop [Transcript](../../../../../crates/e-desktop/src/live/transcript.rs) drops persisted sequence identity after page validation, using `Id::Fixed` for many rows. `live::Client::flush` has a suffix fast path and a full materialization path. [Chat](../../../../../crates/e-desktop/src/desktop.rs) uses positions, length deltas and content comparison for several view targets. |

The earlier audit at `8f75a91` observed an architecture test failure through `actor → tasks → tasks::session → actor`. Reproduce against the implementation base and restore the gate as part of ownership work if still present. Do not infer a runtime deadlock or treat the old run as current verification.

Coordinate with `doco:shared-session-server` on existing service behavior and native evidence, `doco:shared-frontend` on framework-independent content, `doco:tool-preview-snapshots` on private blobs, and `doco:desktop-history-prefetch` and `doco:desktop-transcript-performance` on batching and suffix updates. Reuse compatible workloads from `doco:desktop-performance-baseline`; that campaign owns full desktop profiling. These are scope references, not dependencies on another change's completion. Current contracts and [ADR-0001](../../../../decisions/0001-document-ownership.md) remain authoritative.

## 2. Overall approach

```text
terminal runner ─┐       one session client per subscription
                 ├──> e-runtime::session_client ──> local_ipc ──> e-server
GPUI live driver ┘             │                                    │
                     validated shared facts                 conversation actor
                         /            \                     /       |       \
                TUI TimelineModel   desktop Transcript  scheduling  binding  recording
                       |                   |                         |          |
                terminal layout     keyed view changes           adapters    storage
```

Arrows show data flow, not Cargo dependencies. Keep `e-runtime` headless and independent of all other workspace crates. `e-frontend` continues to depend on neither the runtime nor the clients. `e-agent` composes terminal effects; `e-desktop` owns GPUI, PTYs and speech. The fixture and browser replica are not IPC clients. The live and fixture desktop drivers use the same view port.

Deliver vertical slices. Establish expected traces first. Migrate protocol handling on the existing wire, then land typed history as one matched client/server upgrade. Refactor the actor behind those checks before changing projection. Measure before and after, then narrow storage access and review physical dependencies. Each slice replaces its old production path; no permanent dual reducers or dual writers.

## 3. APIs and data model

These are proposed Rust interfaces. Names and visibility within a package may vary; ownership and failure semantics are fixed.

### Session client

```rust
async fn attach(endpoint: &Endpoint, target: AttachTarget, options: AttachOptions)
    -> Result<(SessionClient, Attachment), ClientError>;
impl SessionClient {
    async fn request(&mut self, intent: Intent) -> Result<RequestKey, SendError>;
    async fn older(&mut self) -> Result<PageRequest, ClientError>;
    async fn next(&mut self) -> Result<Delivery, ClientError>;
    fn commit(&mut self, token: DeliveryToken) -> Result<(), ClientError>;
    fn cursor(&self) -> Cursor;
}
```

`AttachOptions` carries client advertisement and bounded deadlines, not UI callbacks. `Attachment` distinguishes initial/replacement pages from resume. The runner installs a staged attachment before exposing its session. Keep terminal and desktop retry cadence, command eligibility UI, localized messages, composer revisions and `history_remaining` outside the client. `Intent` represents existing typed actions, takeover, exact shell release and detach; a UI cannot set the envelope's binding, generation or request ID arbitrarily.

`RequestKey` pairs a fresh local connection incarnation and checked monotonic wire ID. Track expected response class and origin, not prompt bodies. Keep one ordinary outstanding mutation as today; separate bounded correlations for branch, MCP and refinement use their existing IDs and lifetimes. Shell release is one-way. Recovery consumes the original request once and creates a new request referring to it. The frontend retains the association between a submitted draft revision and its key. The protocol layer does not decide what to clear or restore.

`Delivery` is a validated update, page or private result with an opaque one-use token. Only one delivery can await commit. Apply to the owning semantic state before committing; painting and external effects are not part of commit. Do not issue a second read or mutation against partially applied state. An application failure that may have changed projection invalidates the subscription: rebuild from an attachment without a resume cursor rather than continuing a partial reducer. A normal disconnect keeps the last committed cursor. A read canceled by another select branch retains decoder progress; a canceled/failed write after possible output retires that connection and reports unknown delivery. Serialization failure before writing is definitively unsent.

### Actor ownership

| Owner inside the existing actor | Owns | Input / output |
|---|---|---|
| Session identity | E ID, checkout, execution directory, lease and epoch allocator | Guarded identity changes; leases are borrowed, never cloned into UI state |
| `SubscriptionSet` | Peers, controller, generation, request fences, stream, replay bytes and page cursors | Join plan, directed reply, sequenced broadcast, departed owners |
| `BindingLifecycle` | Source/candidate worker handles, startup evidence, deadlines, retirement and recovery mode | Qualified transition or explicit failure; never sends the queued body itself |
| `SubmissionScheduler` | Ordered entries, captured destinations, pending dispatch, steering and edit/cancel ownership | `next(&Facts) -> DispatchDecision` and correlated progress |
| `OperationCoordinator` | Native controls, Record phase, MCP, route confirmation and local shell hold | Typed barriers, deadlines, reconciliation effects |
| Existing task coordinator and task state | Decisions, launches, result/receipt ownership, child status | Task events, qualified result offer and settlement |
| Existing `LiveTranscript` and `LiveState` | Durable recording/coverage versus bounded current projection respectively | Confirmed storage outcomes versus snapshot events, never interchangeable |

Keep event serialization and effect execution in the existing module-level `run` loop. State owners accept scoped inputs and return decisions or owned effects; they do not take `&mut Actor`, a shared registry lock or each other's mutable internals. A completion names its owner and binding/operation where applicable. Extract startup status types into their owning task state; let independent startup return a plan to the actor for registry admission rather than importing ancestor orchestration into the task leaf.

### Typed history and storage

Introduce headless `ToolFacts { kind, operand, status }` with category `Command | File | Search | Tool | Native`, an optional bounded display operand and status `Started | Completed | Failed | Cancelled | Unknown`. Map unclassified tools to `Native` without an operand. Keep the summary for copy/export compatibility. Both `HistoryFact::Tool` and `ToolSnapshot` carry facts. Do not add raw provider types. Introduce `ConflictReason` for actionable storage conflicts, retaining a generic diagnostic case. Keep `Busy`, `Locked`, `UnsafePath` and integrity errors distinct. UI maps reason codes to actions and localized text; `Display` is not a dispatch key.

Within `e-server`, expose narrow inspection, catalog and workspace-maintenance handles over existing storage facilities. Retain `Conversation` as the leased writer. Inspection includes bounded resume/history/task reads; catalog refresh has an explicit write path. Maintenance includes temporary allocation and identity-checked deletion, project deletion and scratch cleanup. Preserve offline history publication as a distinct operation with its existing checks. Do not export a database connection or move transaction policy into a frontend. Existing public entry points may delegate for compatibility; clients use the narrowest handle, not a duplicate store implementation.

### Identity and view changes

Use a headless key vocabulary, not a shared UI object. Scope keys by conversation. Durable keys use storage sequence. Submission keys use actor stream and submission ID. Tool keys use stream, binding and activity ID. Assistant keys use stream, binding, turn/step and channel when qualified; otherwise issue a fresh local key and retain the projector's explicit correlation. Other transient rows use a view incarnation and monotonic ordinal. Neither missing IDs nor equal text imply equality. `DisplayId` remains the terminal surface identity; map logical keys to existing owners rather than adding a second store.

Desktop's proposed port carries `ChangeBatch { chat, incarnation, base, revision, changes }`. Changes are `Reset`, `Prepend`, `Append`, `Update(key, expected_revision, patch)`, `Replace(old_key, item)` and `Remove(key)`. A suffix is an update, not a new item. A reset is a complete bounded projection for that chat, with a fresh base. Keep view-batch revision separate from per-item source revision, storage watermark and IPC sequence. Use immutable shared item payloads where beneficial; UI indexes are derived lookup positions only.

## 4. Algorithms and rules

### Receive and reconnect

1. Use the existing version handshake and the existing choice between `Attach` and `AttachWithCharts`. Validate requested identity and mode before consuming the preamble. Do not preallocate from a peer-supplied count. Share a maximum state-frame count derived from the server's bounded row and singleton capacities. Enforce it on production and consumption, with existing per-frame and attach time bounds. Stage only one preamble; consume frames in order and reject duplicate singleton sections.
2. Validate [page and cursor rules](specs/session-client.md#requirements) against the requested cursor, including the independent `before` value. Stage a replacement off-view, then swap it as a unit. For resume keep the existing projection and apply the contiguous suffix. An empty page with a decreasing cursor is progress. Desktop may ask for another page until its batch is satisfied; a display cap stops prefetch without corrupting the protocol cursor.
3. Match direct replies by origin and class, not by comparing all replies to the latest generation: a takeover changes generation before its own reply, and a send can trigger a binding change. Invalidate stale private decisions and confirmation rights on ownership change. Reject unexpected current-connection frames, discard retired-connection completions and keep private results out of replay. Do not synthesize acceptance, retry a mutation or request a native worker on reattach.

### Decide and execute

Use `BindingPhase = Detached | Starting(attempt) | Active(source) | Switching { source, candidate, reservation } | Retiring(resources) | AwaitingSend(recovery)` for mutually exclusive lifecycle stages. A candidate owns its own readiness accumulator; the committed source remains the authority until commit. Keep independent approvals, queue, pending result delivery and cleanup holds outside the phase. Preserve fresh-only restart intent after confirmation. Timeout or failure destroys only resources owned by that transition. Do not clear unresolved ledger entries to make a phase transition succeed.

Build a read-only `Facts` snapshot for the current turn of the loop. Intersect adapter implementation support with the binding's existing `Capabilities` and restrictions, then call `check(operation, &facts) -> Result<(), BlockReason>`. Unsupported, unavailable, pending, unconfirmed and stale are distinct. For a detached target, use static support for planning only; require qualified startup before dispatch. Adapter modules normalize provider evidence, including native collaboration and background settlement. Common scheduling must not inspect provider tool names, status text or raw JSON. Keep provider selection, launch profiles and transport interpretation at composition/adapter boundaries.

| Decision | Additional rule beyond applicable identity and authority checks |
|---|---|
| Enqueue vs dispatch | A valid queued send can wait through barriers. Preserve priority, FIFO, captured route, DSH admission exception and existing steering/cancel rules. Only dispatch consumes an available execution slot. |
| Advance a Record | Wait for its own correlated baseline/body/settlement/restoration and native idle evidence; the Record must not block its own reconciliation. |
| Switch agent | Reserve the source epoch, watermark and submission; revalidate before committing. Hold pending decisions, in-flight receipts and unresolved collaboration. A qualified child can keep its original owner. |
| Switch worktree or reload | Apply the operation's additional lease, directory, task and queue restrictions. Never reuse a native binding from another checkout. |
| Offer result or shut down | Require the owning idle binding for delivery. Shutdown separately checks subscriptions, pending effects, queues, tasks and the service's final admission fence. |

Keep the event loop deadline-driven. Preserve the ordering of control settlement, title work, MCP, Record progression, task offers and queued dispatch, including the candidate guard. Re-evaluate after effects that change evidence. Storage and native operations carry correlation across awaits; never hold frontend state or registry guards over I/O. Preserve snapshot publication order when file writes are pending. Drop a slow subscriber under the existing bounded policy, then reconcile controller loss and exact shell/recovery ownership. Service shutdown bypasses ordinary backpressure and waits for owned cleanup.

### Upgrade durable facts once

- At the baseline SQLite is v16 and local IPC is v33. Use the next unused version of each at implementation, in one coordinated rollout. Add a nullable `records.tool_facts` JSON column in the existing immediate migration transaction. Store typed facts alongside the existing body, not in its strict serialized export shape. Insert them in the same transaction as the record. Copy safe facts but not `tool_preview` in branch SQL. Do not scan/rewrite legacy history on upgrade.
- Derive facts before formatting in all producing paths. Reuse the existing operand sanitization and byte limits; generic child rows have no operand. Keep the supplemental field out of `record_json`, indexes, part files and handoffs. Load it only for local history as with preview metadata. For NULL on legacy rows recognize only the known exact outcome tokens, alone or after the final historical ` · ` separator; recognize a generic `Started` separately. Never parse an operand out of prose. Unknown tokens or invalid non-NULL optional metadata yield neutral unknown, not success. Keep pre-upgrade read-only queries valid without the new column.
- Preserve strict decoding and local frame bounds; include added bytes in page sizing. If necessary shorten the page at record boundaries and return the correct exclusive continuation, without skipping records. Reject incompatible binaries at handshake. No automatic downgrade or destructive data rollback: test on copies, stop old writers before upgrade, and restore a pre-upgrade backup only with explicit operator approval. Do not run an older binary against a newer schema.

### Apply a keyed batch

1. Normalize identity before grouping. Retain an existing key on enrichment; rekey atomically only with a correlated echo or proven replacement. Without proof, a replacement snapshot reconciles durable keys only. Never preserve a target by comparing message text.
2. Validate chat incarnation, base revision, ordered operations, key uniqueness and expected item revisions against the touched keys before mutation. Ignore already applied batches. On a gap request one local reset from the owning projector; ignore further deltas until it arrives. A reset cannot start service work. Coalesce adjacent suffixes only for the same key and revision chain. No unbounded delta queue.
3. Capture the first visible member key and pixel offset (terminal: logical row offset), follow mode and manual targets. Splice changed ranges; invalidate changed groups and neighbors whose spacing or copy affordances depend on them. An index rebuild after a structural change is allowed, not full semantic replay. Keep byte/item caps, discard evicted mappings and invalidate asynchronous work by incarnation, key and source revision.
4. Restore surviving targets after measurement. On eviction use the nearest surviving successor, then predecessor, for the scroll anchor; clear missing manual targets and resume ordinary Preview selection. Preserve tail mode only if previously following. Split `Chat` into session, composer, transcript, viewport, Preview, gallery and motion owners; retain one GPUI coordinator for focus and window effects. No additional entities solely for layering.
5. In desktop settings add optional `selected_history` under the existing conversation-specific Preview preference. Persist a durable sequence only, never a transient ID. Read old `selected` positions as a one-time bounded hint on the initial restored list, not after prepend or reconnect. A durable key wins; if absent from the loaded window fall back normally without scanning all history. Write legacy `selected` as null on new saves. Keep fixture settings separate.

## 5. Fixed decisions and discretion

The four increments, one serialized writer, module-first boundaries, evidence checks, matched ABI upgrade, typed compatibility path and no-replay rule are fixed. There are no open design prerequisites. Local names, data structures, cache representation, instrumentation implementation and commit granularity may vary within these contracts. Use existing tracing/profiling support before adding dependencies.

No physical split in this package. Evaluate `e-client` and `e-store` separately after both clients use the interfaces. Recommend a follow-up only if a prototype or dependency analysis demonstrates an avoidable production dependency or repeatable build-cost reduction, with a viable public API, lockfile, release order and archive verification plan. Otherwise retain the modules. Preserve the current production dependency direction, backend isolation, executable owners and offline operation either way.

## 6. Verification and documentation impact

[Execution tasks](tasks.md) map the [client](specs/session-client.md), [service](specs/session-coordination.md), [history](specs/storage-and-history.md), [view](specs/transcript-updates.md) and [measurement](specs/verification.md) scenarios to gates. Run them against synthetic workspaces and temporary state roots. Compare a fixed trace of semantic events and expected effects at the protocol boundary, then integration-specific projections. Do not equate different page batching, chart advertisement or private UI behavior with semantic drift. Preserve independent process fixtures for actual delivery counts and interruption races.

Use existing timing and Tracy opt-ins. Use finite stage/reason enums, monotonic process-local spans, bounded aggregates and a nonblocking drop counter. Correlation handles expire with their owners. Count reset reasons, semantic rows touched, layout invalidation and cache reuse. Compare equal release workloads and paired Cargo builds with the same toolchain, features, cache policy and host. Keep raw traces out of the repository. Report unsupported observations, never substitute estimates.

At delivery, synchronize only the implemented ownership, ABI, storage, session and presentation changes identified by the target specs. Update [performance methodology](../../../../guides/performance.md) and [testing guidance](../../../../guides/testing.md) only for durable new procedures. No README, ADR, generated Bridge reference or current-contract edits at proposal time.
