# Execution tasks

Follow the [implementation design](implement.md) in four increments. IDs are stable across reviews. These are delivery tasks, not a record of drafting this package. Record evidence and any blocked gates under Verification.

## 1. Share client behavior and type cross-boundary facts

- [x] 1.1 Establish the baseline and cross-client reference traces.
  - Acceptance: Record the executing revision, dependency graph, architecture gate result and representative workload counters. Use synthetic cases with independent expected observations for [V1](specs/verification.md#v1-conformance) and [V3](specs/verification.md#v3-comparable-workloads). Identify prior failures separately; do not encode them as expected behavior.
- [x] 1.2 Extract the headless attachment decoder and cursor state.
  - Dependencies: 1.1
  - Acceptance: [C1 and C2](specs/session-client.md#acceptance-scenarios) pass at the protocol boundary, including invalid preambles, cancellation during reads, distinct sequence domains, filtered pages, resume and replacement. The existing ordered, bounded local transport remains the only conversation transport.
- [x] 1.3 Add request, control, private reply and disconnect handling to the shared client.
  - Dependencies: 1.2
  - Acceptance: [C3](specs/session-client.md#c3-request-ownership) distinguishes unsent from unknown, rejects stale ownership and verifies that a takeover update can precede its reply. No composer contents enter shared protocol state beyond the outgoing action.
- [x] 1.4 Migrate the terminal runner, including side subscriptions and private effects.
  - Dependencies: 1.3
  - Acceptance: [C1–C4](specs/session-client.md#acceptance-scenarios) pass for the terminal integration. Preserve existing effects, draft checkpoints, side focus, shell holds, branch and MCP routing. No blocking work occurs under a frontend state guard.
- [x] 1.5 Migrate the native desktop driver and remove duplicate protocol decisions.
  - Dependencies: 1.3
  - Acceptance: [C1–C4](specs/session-client.md#acceptance-scenarios) pass for desktop, including chart advertisement, deferred history demand, background subscriptions, edits and refinement. Fixture mode remains isolated. Desktop retains its own presentation cadence.
- [x] 1.6 Replace text-based conflict handling at the storage and UI boundary.
  - Dependencies: 1.1
  - Acceptance: [H3](specs/storage-and-history.md#h3-conflicts-and-leases) passes with changed diagnostics and localized desktop messages. No destructive action or automatic retry depends on error prose.
- [x] 1.7 Deliver typed tool facts, the additive migration and the paired IPC upgrade together.
  - Dependencies: 1.4, 1.5
  - Acceptance: [H1 and H2](specs/storage-and-history.md#acceptance-scenarios) pass for ordinary, wrapped, branched and delegated history, including legacy and unknown outcomes. Test mixed-version refusal, page sizing, migration failure and unchanged exports. Both clients stop parsing summaries for status.
- [x] 1.8 Verify protocol convergence against an isolated service.
  - Dependencies: 1.6, 1.7
  - Acceptance: Run [V1](specs/verification.md#v1-conformance) with both client integrations and a real local service using deterministic native fixtures. Compare expected semantic observations and dispatch counts, not identical UI frames. Synchronize delivered client, IPC and persistent-format facts before shipping the increment.

## 2. Make actor state ownership explicit

- [x] 2.1 Separate task startup and result ownership from actor orchestration.
  - Dependencies: 1.8
  - Acceptance: [S5](specs/session-coordination.md#s5-tasks-and-shutdown) passes for independent launch and child delivery. The server module graph is acyclic, including `tasks::session`. Run the complete architecture target without changing cycle detection or adding exceptions.
- [x] 2.2 Extract subscription, replay and controller state.
  - Dependencies: 2.1
  - Acceptance: [S1](specs/session-coordination.md#s1-control-and-replay) and [C2](specs/session-client.md#c2-independent-cursors) pass through the service. Replay limits, generation fencing, atomic registration, private responses and cleanup after eviction are preserved.
- [x] 2.3 Separate backend support, negotiated evidence and operation eligibility.
  - Dependencies: 2.1
  - Acceptance: [S4](specs/session-coordination.md#s4-provider-evidence) passes for qualified, unavailable and uncertain cases. The same policy reports distinct typed holds for dispatch, handoff, worktree switch, Record advancement, reload, delivery and shutdown. No unsupported path gains a permission.
- [x] 2.4 Isolate binding lifecycle, startup evidence and handoff rollback.
  - Dependencies: 2.2, 2.3
  - Acceptance: [S3](specs/session-coordination.md#s3-handoff-and-recovery) verifies candidate failure and retirement, source revalidation, fresh-only recovery and scoped cleanup. A candidate cannot send before commit; retired callbacks cannot mutate a replacement.
- [x] 2.5 Move submission ordering, steering and operation barriers behind scoped transitions.
  - Dependencies: 2.4
  - Acceptance: [S2](specs/session-coordination.md#s2-queue-and-operation-barriers) and [S4](specs/session-coordination.md#s4-provider-evidence) pass, including compare-and-replace, cancellation races, no-run settlement, compaction and temporary route restoration. The recording path still fences dispatch and persists only qualified outcomes.
- [x] 2.6 Verify integrated scheduling, task receipts and shutdown.
  - Dependencies: 2.5
  - Acceptance: Run [S1–S5](specs/session-coordination.md#acceptance-scenarios) under interleaved control, queues, slow subscribers and late events. Verify cleanup under backpressure and no idle polling. Update delivered ownership and evidence rules in architecture and runtime contracts.

## 3. Preserve identity through incremental projection

- [x] 3.1 Introduce scoped keys and source revisions at the projection boundary.
  - Dependencies: 2.6
  - Acceptance: [T2](specs/transcript-updates.md#t2-replace-and-evict) distinguishes repeated content, old bindings and live versus durable IDs. Terminal retains one `TimelineModel`; desktop retains history sequences. Correlation, not text, establishes replacement.
- [x] 3.2 Deliver ordered keyed changes to the desktop port and narrow terminal invalidation.
  - Dependencies: 3.1
  - Acceptance: [T3](specs/transcript-updates.md#t3-patch-recovery-and-cost) passes for both projection paths, including deterministic materialization comparison and desktop local reset on a dropped batch. No full transcript transfer on ordinary prepends, stream suffixes or tool enrichment. Match live and fixture desktop semantics.
- [x] 3.3 Move selection, folds, scroll anchors and asynchronous Preview work to keys.
  - Dependencies: 3.2
  - Acceptance: [T1 and T2](specs/transcript-updates.md#acceptance-scenarios) pass through history prefetch, grouping boundaries, tail changes, clipping and delayed images. Old desktop layouts open; only durable targets persist. Preserve exact copy source and view-specific reveal behavior.
- [x] 3.4 Partition desktop chat state and verify independent views.
  - Dependencies: 3.3
  - Acceptance: [T4](specs/transcript-updates.md#t4-independent-views) passes with tab retirement, background updates, picker focus and split panes. Each state owner controls its own mutations. Synchronize delivered projection, presentation and desktop state rules.

## 4. Enforce access boundaries and verify the integrated change

- [x] 4.1 Separate passive inspection, catalog updates, maintenance and leased writes.
  - Dependencies: 3.4
  - Acceptance: [H3](specs/storage-and-history.md#h3-conflicts-and-leases) and [H4](specs/storage-and-history.md#h4-offline-independence) pass. Exercise real offline list, history, task and maintenance callers. Desktop performs no native operation through storage. Preserve transaction boundaries, task ownership, isolation, lease checks and cleanup retry behavior.
- [x] 4.2 Add bounded diagnostics for session, storage, task and projection phases.
  - Dependencies: 4.1
  - Acceptance: [V2](specs/verification.md#v2-diagnostic-isolation) passes with disabled, enabled and saturated instrumentation. Verify bounded retention and cleanup. Update the profiling guide for new definitions and reproducible procedures.
- [x] 4.3 Compare workloads and decide whether to propose physical extraction.
  - Dependencies: 4.2
  - Acceptance: [V3](specs/verification.md#v3-comparable-workloads) and [V4](specs/verification.md#v4-package-decision) include equal-work before/after measurements, deterministic counters, build provenance and separate client/storage decisions. Explain regressions or missing measurements. Do not introduce a new package in this change.
- [ ] 4.4 Run final integration checks and review current-document impact.
  - Dependencies: 4.3
  - Acceptance: All five target specifications have evidence against the integrated revision; verify [the design gates](implement.md#6-verification-and-documentation-impact) and commands below. Recheck the production graph, client parity, ABI, offline compatibility, privacy and workload results. Synchronize only delivered facts, identify deferrals and leave any unverified required task open.

## Verification

### 1.1 Baseline

Verification: clean `b785ca3697802c273cdfdaf3fbfcd11b80eb6b61`, GPUI `881186a7`, Windows x86_64 MSVC, rustc 1.99.1 (58cf8f9c3), default features. `cargo test --locked -p e-server --test architecture` reproduced 11 passed, 1 failed: `server_production_modules_are_acyclic_and_isolated` found `shared_session::actor → tasks → tasks::session → actor`. Prior defect, not an accepted exception. `cargo tree --locked -e normal --prefix none -p <package>` (unique first two fields): e-agent 485 name/version pairs, direct workspace edges to runtime, server and TUI; e-desktop 497, direct edges to runtime, server and frontend. TUI brings frontend to e-agent. No package split.

Verification: `CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked -p e-agent -p e-desktop` with CARGO_TARGET_DIR set to target/paired (fresh target then incremental, warm dependency sources, Cargo defaults otherwise) 225 s clean, 26.80 s after touching [shared_session.rs](../../../../../crates/e-runtime/src/shared_session.rs), 17.25 s after touching [db.rs](../../../../../crates/e-server/src/storage/db.rs). Timestamp invalidation without a semantic change. Concurrent baseline builds on this host; noisy observations, not speedup evidence. Repeat with the same invalidations. [Synthetic trace v1](reference-traces.md) defines independent outcomes and negative controls for V1/V3.

Verification: baseline production sources plus workload test only, `CARGO_PROFILE_RELEASE_DEBUG=0 cargo test --release --locked -p e-desktop live:: -- --nocapture`: 19 passed, including real local service/two subscriptions/60 records/takeover, scripted stream disconnect and resume, and fixture reattach. Repeated `scrollback_stream_and_tool_workload_v1 --nocapture --test-threads=1` on that binary: 54 final items, 16 full emissions, 489 materialized items, 12 suffix deliveries. No per-view layout, frame, cache or reconnect counters on this path yet. Not proof of cross-client conformance or of native manual interaction.

Terminal baseline: `CARGO_PROFILE_RELEASE_DEBUG=0 cargo run --release --locked -p e-agent --example timing_frames` (1002 messages, 120 frames each, profiling disabled). 80×40, 160×50, 240×70 respectively: p50/p95 ms 1.049/1.479, 1.865/2.363, 3.198/3.956. All had 1 rebuild, 119 patches, 60 Preview rebuilds, 0 Preview patches, 59 reading moves. Preview rows 330/210/180; cached lines 3404/2671/2604.

### 1.2 Decoder and cursors

Verification: `cargo test --locked -p e-runtime --lib -- session_client:: local_ipc::` passed 7 on the Windows host above. Negotiated private endpoint, staged initial, replacement and resume, malformed and truncated sections, frame count, duplicate tasks, unbound decisions, wrong identity, history order and watermark, individual resume mismatches, unsolicited and non-advancing older pages, empty advancing page, gap, uncommitted delivery and transport cancellation. The follow-up below includes a populated replacement, interleaved private result and both cursor domains. Client integration remains a separate gate. `cargo test --locked -p e-server --lib shared_session::actor::` 2 passed (narrow smoke check only).

### 1.3 Protocol ownership

Verification: `cargo test --locked -p e-runtime --lib -- session_client:: local_ipc::` 11 passed. Real isolated connections covered private reply between older request and page, control before takeover reply, single-use recovery, reused IDs across connections, exact shell release, changed binding before refinement, wrong reply class, oversize unsent vs failed write unknown and retired connection. The replacement includes a partial assistant, waiting submission, child task and decision. No submitted body is retained by the request tracker. These are protocol tests, not acceptance of either frontend migration.

### 1.6 Maintenance refusals (independent of client migration)

Verification: `cargo test --locked -p e-server --lib storage::tests::` 11 passed. Empty private file, changed diagnostics, crossing child history, held lease, pending task, an uncertain input after dropping the transition wait, temporary ownership and replaced directory, tombstone retry. `cargo test --locked -p e-desktop live::tests::` 7 passed with pinned GPUI, including localized refusal through the offline driver and the Windows locked-file retry. Only the pre-existing temporary lease wait retries automatically. `cargo fmt --all --check` passed.

### 1.4 Terminal migration

Verification: `cargo test --locked -p e-agent --bin e shared_frontend::` 6 passed, including a real two-pane IPC fixture with draft edits, lost reply, gap, sibling control change, retained resume, binding and reused request ID. The [terminal runner](../../../../../tools/accept.mjs) with `--only tui --no-build` and output under target/accept-state 7/7 passed on the migrated debug pair (`CARGO_PROFILE_DEV_DEBUG=0`, temporary portable markers in this worktree's disposable debug directory, isolated case config/state; run `e-accept-S719Fb`). Includes Pi loopback handling, commands, temporary route, two Codex loopback turns, Antigravity and DSH ACP PTY peers and settings. Not physical terminal or hosted-provider qualification.

Initial PTY runs: Windows development-root resolution in the isolated environment returned `missing development data directory`; portable selection avoided reliance on a real user directory. The old Pi fixture counted isolated title generation as an extra ordinary turn, reproduced on the baseline paired binaries. The corrected fixture separately requires one title with no tools or extra history and retains exact ordinary request/receipt assertions. Baseline `pi-route` passed on rerun (`e-accept-xck2vA`).

### 1.5 Desktop migration

Verification: `cargo test --locked -p e-desktop live::` passed 20 on Windows. The driver now consumes staged attachments and committed deliveries, keeps display demand separate from the protocol cursor, and sends typed intents. The scripted peer verifies chart advertisement, edit compare-and-replace, a refinement before its direct reply, stale directory rejection and a deliberate gap (4 after 2) reconnecting from 2. Existing two-subscription service, resumed binding, gallery and fixture tests passed. See the shared trace below. Native view interactions are also part of increment 3.

### 1.7 Typed history and migration

Schema 17 and local IPC 34 were exercised together. Scoped server checks passed 18 cases including read-only v16 access, upgrade of a copy, forced migration rollback, malformed optional facts, reopen, branch privacy, export JSON and handoff filtering, delegated status, oversized pages and missing blobs. Runtime IPC/client checks passed 11 including incompatible protocol rejection. Desktop `live::` passed 21, terminal `shared_frontend::` 6 and scoped `e-tui` 192. Synthetic Codex (including typed command snapshot on replacement), Pi, Antigravity (native/shared/managed), DSH shared and DSH ACP targets exited successfully. Offline PTY acceptance passed with paired debug binaries (`e-accept-Yw9a2j`).

Verification: On Windows, compared the baseline b785ca3 and candidate e7fe960 using matching `CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked -p e-agent -p e-desktop` binaries. A local Python/SQLite probe populated a private CLI-created v16 store with 70 records across an ordinary and delegated conversation, a manual title, draft, attached paste, preview descriptor, one consumed task and settled and uncertain deliveries. Inspected tasks and pending deliveries on a copy without migration or lease files. Writable open advanced only the copy to v17, with 70 NULL optional facts and identical prior columns across all tables. Integrity, foreign keys, repeated reopen and CLI resume, history list/read/tasks/pending/pastes/paste and index/part comparison passed (excluding fresh revision/file IDs and absolute output path). The baseline remained v16. A separate CLI-only build orders JSON keys differently due to Cargo feature unification; this was not used for byte comparisons. The scoped storage, history paging, delegated projection and recording rerun passed 16 tests, including branch copies, failed migration rollback and private metadata exclusion from handoffs.

### 1.8 Cross-client convergence

Verification: Windows, e7fe960 plus the acceptance changes, `CARGO_PROFILE_DEV_DEBUG=0`. Both `session_trace_v1` cases passed against the [same peer](../../../../../crates/e-agent/tests/support/session_v1.rs). They exercise the terminal pane and desktop subscription with separate expected observations: advertisement, duplicate-looking users, binding and waiting queue, private acceptance interleaved with an empty advancing page, older records, lost second reply, resume at S:3/end, title, takeover update before reply, rejection of 7 after 5, and R:12 replacement with partial answer, decision, child and queued entry. Invalid attachment forks, partial-frame reads and truncated input are tested at the shared decoder/transport rather than exposing raw I/O to either frontend. The desktop GPUI edit case changes the draft before the acceptance arrives. The separate two-pane test exercises sibling isolation.

Verification: `cargo test --locked -p e-agent --bin e shared_frontend::` 7 passed; `cargo test --locked -p e-desktop -- live:: desktop_keyboard_ownership_and_live_editing` 23 passed; `cargo test --locked -p e-runtime --lib -- session_client:: local_ipc::` 11 passed. `cargo test --locked -p e-agent --test pi_shared` passed, including [the process oracle](../../../../../crates/e-agent/tests/pi_shared/convergence.rs) with an isolated e-server, controller, observer and deterministic Pi worker. Abandoned the second private reply after independent queue observation, resumed and took control. Only the second echo replayed. Exactly one worker start and two ordinary prompts were recorded after service shutdown, with no pending deliveries. Separate `resume_presence`, `codex_native`, `antigravity_native` and `dsh_shared` targets passed; no hosted inference. Workspace formatting passed; scoped Clippy passed with warnings. Reviewed the delivered architecture, IPC and storage updates. The architecture target still fails the original cycle (11 passed, 1 failed); this is the next task, not an exemption.

### 2.1 Startup and delivery ownership

Verification: On Windows with `CARGO_PROFILE_DEV_DEBUG=0`, the complete `e-server` architecture target passed all 12 tests, including the production graph without changes to the scanner. The task leaf returns a validated plan or the existing startup monitor; only the registry admits a new actor. `codex_native` verified repeated call identity and that the first real subscriber controls the independent session. Its scoped handoff, child, shell, eviction, queue, steering and idle-shutdown scenarios also passed.

Verification: `pi_shared` now forces both receipt orders against an isolated service. In one run the last frontend leaves before the receiver registers; in the other the follow-up settles before the receipt arrives. Each holds the service past its two-second grace. A duplicate early receipt is rejected while the first is held, and the ledger remains Delivered until both events. Each run verified one child, one consumed result, same-binding reattachment during grace, clean shutdown and lease reacquisition. The companion long-follow-up test and the Antigravity and Windows DSH ACP fixture targets passed. No live provider was used.

### 2.2 Subscription authority and replay

Verification: On Windows, `CARGO_PROFILE_DEV_DEBUG=0`, `e-server` history tests (2) and the architecture target (12) passed. The new isolated service case resumed from an empty advancing page while a second peer kept its own original cursor. Both received the same contiguous control suffix, no private reply leaked into replay, and the resumed peer reached the oldest record once. The Desktop 60-record history/takeover case and `resume_presence` passed. `codex_native` exercised racing takeovers, a stalled winner, healthy-reader continuity, replay overflow and snapshot replacement, local shell fencing, MCP privacy and mid-turn decisions. `pi_shared` exercised last-detach recovery, both receipt orders and the two-dispatch oracle. Scoped Clippy finished with warnings.

### 2.3 Operation eligibility

Verification: On Windows, `CARGO_PROFILE_DEV_DEBUG=0`, 14 scoped actor, recording and Pi reload tests passed. Negative cases include a DSH socket advertising features the shared path cannot use, settlement without admission, a disabled steering binding receiving a turn signal, a stale handoff epoch and an open Record awaiting the Pi idle fence. The Record can reconcile without unlocking dispatch, delivery, handoff or shutdown. An eligible live child does not prohibit a handoff, but the ledger still blocks worktree changes and reload. The complete architecture target passed 12 tests. Scoped Clippy finished with warnings.

Verification: `pi_shared`, `codex_native`, `antigravity_native`, `dsh_shared` (3 cases) and Windows `dsh_acp` passed. These include matching Pi admission and idle, Codex steering in both evidence orders and ambiguous/rejected outcomes, unconfirmed ACP background work, disabled/invalid experimental configurations, incompatible DSH framing and admission without settlement. These are native process fixtures, not hosted provider tests.

### 2.4 Binding transitions and handoff

Verification: Windows, `CARGO_PROFILE_DEV_DEBUG=0`. `codex_native` exercised both delivery classes, failed readiness, cancellation, changed checkout identity during preparation, target rejection after commit, retired MCP access and a live child outlasting the switch. Fixture-owned file locks verified candidate exit before cancellation returned and source exit before the destination read its first prompt. On checkout change the candidate sent nothing and the original source accepted the next prompt after restoration. `pi_shared` now transfers control during recovery and rejects the previous owner's confirmation even with a reused request ID. Decline followed by a new confirmation starts exactly one fresh worker; the native log contains the uncertain attempt only once. The durable ledger retains that uncertainty. Antigravity, DSH socket and ACP fixtures, presence, 7 scoped actor and recording cases and all 12 architecture checks passed.

### 2.5–2.6 Scheduling, operation barriers and shutdown

Verification: Windows, `CARGO_PROFILE_DEV_DEBUG=0`. Full `codex_native`, `pi_shared`, `antigravity_native`, `dsh_shared`, `resume_presence` and Windows `dsh_acp` fixture targets passed. The Codex queue fixture now gates the first waiting turn between dispatch and native admission. Editing its exact body is refused, while the earlier waiting edit succeeds and a stale edit fails. The native log and delivery ledger still show the original order, a single attempted ambiguous turn and no send of the following entry. Mixed captured routes, preparing cancellation, both steering evidence orders, Pi withdrawal and no-run handling, compaction, MCP ownership, temporary route restoration and lost-worker recovery passed. The two Pi receipt orders, reattachment and lease checks from 2.1 were included. The backpressure scenario was rerun with the evicted reader left open through service exit: timely control release, contiguous healthy stream, pending approval, detached settlement, snapshot, graceful exit and successful offline lease reacquisition.

Verification: 12 architecture, 8 focused server and 11 IPC/client tests passed. Scoped server Clippy finished with warnings outside the actor. Reviewed the event waits: native operations arm only the current owner's deadline, inactive branches remain pending, and service stop uses an independent watch. A local current-thread Tokio probe ran `Service::serve` on a private endpoint with one attached new Pi conversation and no worker launch. After 250 ms warmup, a three-second wait for an external thread wake parked the runtime once, the same count as the empty-runtime control after shutdown. This checks quiescence, not hosted inference or a timing threshold.

### 3.1 Scoped projection identities

Verification: On Windows with `CARGO_PROFILE_DEV_DEBUG=0`, passed 30 terminal state and projection tests, 7 terminal integration tests, 24 desktop live and interaction cases, 11 client/IPC cases, the full `pi_shared` fixture and all 12 architecture checks. The new terminal test first reproduced a source revision changing from 2 to 3 solely because two history records were prepended. Moving the appended page within the existing store preserves the newer nodes. Both projectors distinguish identical durable messages from a live answer, finalize the stream in place and keep old owners when the next binding reuses native IDs. The desktop tool test verifies one preparation/call/result key and retained output. The Pi fixture initially observed no submission ID for expanded skill instructions; both events now carry the same Record owner. Terminal and desktop preserve the compact skill, accompanying message and original copy text. This verifies projector identity, not desktop batch delivery, persisted selection or delayed image work (3.2–3.3).

### 3.2 Keyed desktop delivery and terminal invalidation

Verification: On Windows, the V1 scrollback fixture compared every delivery with the complete projector order, source versions and items. It still ended with 52 numbered records, one growing answer and one settled tool. One initial reset, 55 materialized items (including the replacement) and 12 suffixes, versus 16 full emissions, 489 items and 12 suffixes in 1.1. These are counts, not a timing comparison. The port rejected a duplicate, a missing base, a corrupt second revision and a late retired reset without partial writes. A local reset rebuilt a fresh view against the offline two-peer service. Initial history could arrive as four entries before the remaining pages; the test now applies every batch rather than ignoring intermediate frames. Both desktop drivers use the same publisher and validator. 43 scoped live, port, settings, gallery and GPUI cases passed with the subsequent view changes. 112 terminal projection, state, model and presentation tests passed. The tool fixture compared the patched terminal lines to forced rematerialization while keeping a previous Markdown revision; legacy test mirrors were invalidating the production cache and no longer do so. Structural regrouping may still relayout. Full terminal compatibility and equal-profile measurements remain integrated gates.

### 3.3 Selection and deferred work

Verification: 46 scoped desktop tests, 133 terminal state, projection, presentation, Preview and model tests, 7 terminal integration tests and workspace formatting passed on Windows. The GPUI fixture selected the second identical read, expanded the run, requested history, merged a boundary read and prepended another page. After measurement the same member, open fold and 4 px offset survived at visual rows 1 and 3. Two stream deltas appeared once without moving the reader; Ctrl+End resumed following. The selected sequence took priority over an old index. Replacement with different durable IDs discarded manual state. The settings test read the old shape and serialized a null index. Back-to-back snapshots reused an image ID with valid and missing paths in both orders; only the current decode affected residency. At 4,096 messages, adding one released the oldest key, rejected its source stamp and restored the successor without a reset. The terminal fixture kept the same paragraph on screen through two prepends, simultaneous tail growth and replacement. Existing Preview race, copy, restored-reveal, gallery, paging and focus cases passed. This is native GPUI test-window evidence, not a hosted-provider or manual hardware run.

### 3.4 Independent view owners

Verification: 66 scoped Windows desktop driver, layout, content, settings and interaction tests passed. A GPUI scenario switches tabs with history outstanding, prepends to the background tab, returns to its model picker, replaces the snapshot, closes the sibling and delivers another batch to the retired key. The initiating composer regains focus and retains its draft, manual scroll, selected member and private route. A different sequence in the replacement fixture first caused default selection, as required; retaining the durable sequences preserved the target. A retired chat starts with fresh viewport, render, editor and motion owners. The terminal two-pane gap and reconnect fixture passed with the other 6 shared-runner cases. Workspace formatting and 12 architecture checks passed. The first terminal invocation without isolated Windows portable roots exited before service startup. With temporary portable markers beside the matched debug pair, all seven [terminal acceptance](../../../../../tools/accept.mjs) scenarios passed with `--only tui --no-build`, including installed Pi and Codex against loopback inference. The markers were removed. No real account traffic was used.

### 4.1 Storage access boundaries

Verification: On Windows, `CARGO_PROFILE_DEV_DEBUG=0 cargo test --locked -p e-server --lib storage::tests::` passed 13 cases and the architecture target passed all 12 without scanner changes. Both v11 layouts remained readable before upgrade; the delegated reader held a fixed watermark while the child appended records and created no lease. `cargo test --locked -p e-desktop live::tests::` passed 8 cases. The offline driver refused project deletion while the lease was held and while an empty private checkpoint remained, then deleted only the history after both were released without a service listener. The storage and Desktop tests cover cross-checkout ownership, unresolved work, changed directory identity and deletion retry.

Verification: Ran the CLI on isolated private roots with no sibling service. Missing roots produced empty resume and history lists without creating directories; v1 listed null activity; v16 list, pending, tasks and delegated read preserved database and file bytes without new leases. Ordinary read and paste recovery retained an orphan artifact that the paired v16 binary had removed and did not upgrade the store. A held lease blocked ordinary reads, paste listing and publication, not passive inspection. Explicit index publication then upgraded only the authorized root, verified the bounded part and left prior records, deliveries, task rows and other artifacts intact. Repeated v17 reads matched the baseline. An actual Desktop `--fixture` process opened and closed under an isolated root without creating a database, service lock or conversation lease directory.

### 4.2 Diagnostic isolation

Verification: On Windows in the debug profile, ran the isolated `codex_native -- failed-handoff` and `pi_shared -- receipts` processes with the collector off, on at its default limit, and saturated at a one-sample limit. In every mode, the failed candidate sent nothing, its source dispatched once and recorded the completed tool, and each Pi receipt order consumed one result after one ordinary prompt. Disabled runs wrote no reports. Enabled runs retained 11–15 samples per service with no losses. Saturated runs retained one sample and reported 10–14 drops per service; aggregate phase counts still accounted for all samples. All three service reports per enabled mode had zero live owners at orderly shutdown. The schema contains only finite labels, opaque numbers, durations and counts; the reports contained none of the fixture prompt, tool, result or workspace sentinels. No live provider or real workspace was used. The runtime IPC/client suite passed 11 and the unchanged architecture target passed 12. Terminal and desktop timing boundaries and unavailable compositor observations are defined in the [performance guide](../../../../guides/performance.md#local-session-diagnostics).

### 4.3 Equal-work comparison and package boundaries

Verification: On Windows x86_64 MSVC, rustc 1.99.1 (58cf8f9c3), GPUI `881186a7`, default features and diagnostics off, reran the retained `b785ca3` release fixture artifacts and compared `874342c` plus the measurement fixtures with `CARGO_PROFILE_RELEASE_DEBUG=0`. Desktop `scrollback_stream_and_tool_workload_v1` ended with 52 users, one exact answer and one settled tool in both runs. Full view emissions fell from 16 to 1, items materialized from 489 to 55, and suffix deliveries remained 12. The 25 candidate release Desktop cases passed, including cold attach, retained replay and expired replacement, and ten alternating GPUI focus changes with two open tabs, zero new commands and the original draft and selection intact. Both debug integrations passed the scripted parity trace in 4.2. The baseline did not record per-mode attach latency, focus-switch work, or enough layout/paint counters for a paired comparison; those timings and compositor frames are unavailable.

Verification: For the same 1,002-message terminal fixture and 120 frames at each size, three baseline and candidate runs gave these median p50/p95 milliseconds: 80×40 (1.193, 1.677) → (0.883, 1.503), 160×50 (1.892, 2.652) → (1.894, 2.622), and 240×70 (3.619, 4.341) → (3.470, 4.296). The repeated runs varied; these are not throughput claims. Frame, cell and byte counters matched, as did 1 structural rebuild, 119 patches, 60 Preview rebuilds, zero Preview patches, 59 reading moves and the prior Preview-row and cached-line totals at each size. The candidate also counted 119 layout reuses per size and 4,785/5,985/8,385 materialized transcript rows, with no corresponding baseline counters.

Verification: The candidate locked paired debug build with `CARGO_PROFILE_DEV_DEBUG=0` and a fresh target took 158.871 s clean, 13.612 s after touching `shared_session.rs`, and 10.023 s after touching `db.rs`, versus the recorded 225/26.80/17.25 s. Both used warm sources, the same toolchain and default features. The baseline had concurrent build load; wall-clock differences are not evidence of faster builds or a reason to extract a crate.

Dependency analysis: `cargo tree --locked -e normal` still has 485 unique names/versions for `e-agent`, 497 for `e-desktop`, and 41 for `e-frontend`, which reaches neither runtime nor server. Desktop's production server imports are storage and environment calls only; live conversation work goes through IPC, and fixture mode uses neither. **Keep the client module in `e-runtime`:** both clients independently need that crate's contracts and types. Extracting the client alone removes no production dependency on either path. **Keep storage in `e-server`:** Desktop no longer needs a general store API, but still depends on the server package for private roots, storage models and limits. It could shed native dependencies only after a separately measured extraction of storage, history/artifacts and platform root handling; CLI would still depend on the server executable, catalog discovery, DSH maintenance and task commands. Remaining error/type coupling and the storage migration, private-root, lockfile, release-order and packaged-CLI verification obligations are not justified by the module evidence alone. No package topology change.

### 4.4 Replacement review

Verification: Independent TUI probes and two owning regression tests reproduced the retained tool snapshot and empty Reading Preview against the pre-fix code. Both passed after clearing retired annotations and restoring Reading only through a durable owner and its section. The test inserts an older durable answer that shifts layout IDs, then replaces the selected answer with identical text under a different sequence; only the real owner keeps Preview. The manual-scroll replacement case and all seven `shared_frontend::` cases passed. Broad integration checks follow below.

Verification: The actor cleanup regression uses real runtime handles with the same diagnostic text for an uncertain run and unconfirmed process teardown. Reinstating the old discarded shutdown result reproduced false idle eligibility. With cleanup recorded by the binding owner, the ordinary error still permits a fresh send; unconfirmed cleanup blocks enqueue, dispatch and automatic shutdown. Candidate startup cancellation, failed commit and source retirement share the typed cleanup guard. A separate owner test rejected candidate dispatch when source settlement failed during retirement despite verified cleanup; that outcome does not impose a permanent cleanup hold. Both tests exercise runtime results at the owning boundary without inducing OS process API failures.

### Integrated gates

- Baseline and final: `cargo test --locked -p e-server --test architecture`; `cargo tree --locked -p e-desktop -e normal` and the equivalent for `e-agent`. Compare isolated clean builds and incremental rebuilds after equivalent client and storage edits with identical profiles and toolchains.
- Transport and storage: `cargo test --locked -p e-runtime --lib local_ipc::`, focused tests for the new client boundary, `cargo test --locked -p e-server --lib storage::tests::` and focused recording, actor and task tests. Use temporary state roots and pre-upgrade fixtures.
- Integrations: `cargo test --locked -p e-agent --test pi_shared`, `--test codex_native`, `--test antigravity_native` and `--test dsh_shared` as separate targets. Run the matching supported experimental fixtures when touched. Distinguish a fixture from verified live-provider support.
- Frontends: scoped terminal projection and shared-runner tests, `cargo test --locked -p e-desktop live::tests::` on supported Windows with the pinned GPUI dependency, and the affected desktop interaction fixtures. Use the [terminal compatibility gate](../../../../guides/testing.md#terminal-compatibility-gate) for changed terminal behavior. Check native scrolling, Preview, focus and tab retirement in addition to reducer outputs.
- Integrated Rust delivery: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked`, and run [the crate verifier](../../../../../tools/verify-crate-packages.mjs) with Node from the repository root for the packaged CLI pair. Follow the [testing guide](../../../../guides/testing.md) for any actual Bridge or packaging changes. A local IPC bump is not a DSH protocol change.
- Documentation: `doco check session-architecture-evolution` plus semantic review of the current architecture, contracts and changed measurement or validation procedures. Do not complete other active changes as a side effect.
