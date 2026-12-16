# Execution tasks

- [x] 1.1 Separate model context from public history and preserve finalized text
  - Acceptance: Long chronological records survive reopen and model delivery; offline projection limits remain separate.
- [x] 1.2 Connect candidate and resumed dispatch to qualified coverage and bound the combined prompt
  - Dependencies: 1.1
  - Acceptance: Fresh context and native deltas are exact, stale continuations fall back safely, and capacity failure preserves the source and input.
  - Delivered: Pi requires a new native wire admission after the preceding seal and rechecks its exact file on startup. A changed candidate seal retries fresh before admission; a checkpoint overlapping the native prefix requires fresh. Codex and Antigravity use the private fresh projection, rather than guessing exact coverage. Antigravity retains complete streamed text in ordered segments. The private handoff is no longer subject to the offline artifact record-count limit.
- [x] 2.1 Expose authorized paged history search and reads on all routed agent transports
  - Dependencies: 1.1
  - Acceptance: An admitted agent can discover and retrieve its conversation records. Raw immutable snapshots require authorization; wrong bindings and conversations cannot read them, and retrieval calls do not feed the record store.
  - Delivered: Separate controller review, scoped one-time grant, UTF-8 cursor validation, field and run isolation, and revocation on settlement, retirement and controller change. Adapters preserve original fields they expose, separately from display. Native permissions and OAuth eligibility remain independent.
- [x] 3.1 Produce and reuse a verified durable conversation compaction checkpoint
  - Dependencies: 1.2
  - Acceptance: <code>/compact</code> and native automatic compaction converge with qualified capacity compaction; reusable native summaries take no second inference. Duplicate, reordered, cancelled, failed, unshareable and split-turn results do not publish unsafe checkpoints. Original records and unsent input survive failure.
  - Acceptance: When a verified native completion lacks a shareable summary, persist a fixed, configurable complete-turn cutoff with prior summary and explicit gap. No fallback inference or sliding truncation. Apply narrower whole-turn projections for known capacity limits on all routes, including cold activation.
  - Accepted adjustment: [estimated input budget](implement.md#accepted-qualification-limits) from positive live model metadata. No exact token claim or guessed default.
- [x] 4.1 Run acceptance and synchronize current contracts
  - Dependencies: 1.1, 1.2, 2.1, 3.1
  - Acceptance: Pi automatic C1 → Codex receives C1 and its full tail → Codex truncation checkpoint C2 → Pi receives C1, any gap and the full C2 tail → reopen restores C2 → an admitted agent can still obtain separate authorization for a pre-C1 tool snapshot. Exercise manual instructions, duplicate/failure/no-boundary and capacity cases as well. Run scoped regressions, installed loopback, formatting and Clippy; synchronize only delivered contracts.
  - Accepted environment limit: use controlled ACP and OAuth peers for Antigravity. Installed account-backed behavior is not certified.

## Verification

### Final joint verification

- `cargo test --locked -p e-server --lib -- tool history context storage::tests backends::dsh::bridge backends::pi::adapter`: 103 passed, including index-only delivery, model-budget refusal on an unsupported endpoint, final input recheck, snapshot write failures and checkpoint reopen. Architecture (12) and DSH ACP passed.
- `cargo test --locked -p e-agent --test pi_shared -- checkpoints`: Pi threshold C1 retained its verified prefix, an unqualified completion preserved it, and Codex received the prior summary and tail. Codex fixed C2; returning Pi saw the gap and all four turns. On a fresh service with a smaller Pi window, the bounded index resolved the omitted failed Bash command. The admitted run also located the Codex command by ID and obtained a one-time approved read of the edit made before C1. Reusing the native ID did not transfer shell identity.
- Full Pi shared, Antigravity, Cursor and Claude peer targets passed. Codex initially timed out because the workspace-change fixture simulated unavailable Git rather than a confirmed mismatch. The fixture now gives Git a different resolvable common directory; the complete Codex target passed without changing production policy. Installed Pi and Codex loopback `--only pi-route,codex` passed (`e-accept-Tumbuw`). Workspace formatting and Clippy passed (warnings).

### Local index and fixed-turn fallback

- `cargo test -p e-server --lib --locked -- history::context storage::tests`: 16 passed. The index-only case retrieves an omitted record using the advertised bounds and ID. The same oversized input without retrieval is refused. Duplicate receipts do not shorten the tail.
- `cargo test -p e-agent --test pi_shared --locked`: passed. The checkpoint fixture uses four configured turns, verifies the earlier native summary, scope-limited transport reduction, unchanged unsent input, Codex fallback and indexed Pi handoff with no second inference. TUI config (11) and server architecture (12) passed. The earlier inference-based checks below describe superseded behavior.
- Repeated the context test with a store reopen between the truncation receipt and projection. Installed Pi and Codex loopback acceptance passed (`e-accept-08bjRD`, staged binaries, `--only pi-route,codex`): Pi reused manual and automatic summaries, retrieved a prior message and used a controller-approved result; Codex completed compaction and reported the turn fallback without an extra request. Workspace formatting and Clippy passed with warnings from Clippy. This does not measure hosted-model token capacity.

### Unified compaction follow-up

- `cargo test -p e-agent --locked --test pi_shared -- checkpoints`: native Pi summary reused without a second request; a duplicate and a later no-boundary compaction did not replace it. The fixture also preserves an unsent input on failed transport-triggered inference and checks the exact tail after destination switch and cold reopen.
- The `pi-route,codex` terminal modules passed with staged binaries (`e-accept-bSRrSX`). Installed Pi 1.10.0 reused both its manual summary with custom instructions and its automatic threshold summary. The loopback supplied synthetic token usage to trigger Pi's native policy; that does not establish an effective model budget before admission. Installed Codex 0.172.0 completed native <code>/compact</code> once and correctly reported no application checkpoint. The Pi companion still required controller approval before releasing a raw historical field.
- The full `pi_shared` integration target passed after updating its control fixture: an unqualified native summary must not be sent to the separate title inference or change the existing title; model restoration and queued submission fences remain checked.
- Scoped server `context` and `storage::tests` passed (5 and 14), Codex `shared-routes` passed, and server `architecture` passed (12). Workspace Clippy passed with warnings, and Doco mechanical checks passed with this change still active. A combined fixture also delivered the latest durable checkpoint and one redacted late tool summary to Codex. Codex completed native compaction without qualified C2 evidence; returning to Pi received the unchanged checkpoint and all later turns. The complete automatic Pi C1 → Codex C2 → Pi → cold-reopen acceptance has not passed.

### Earlier delivery

- `cargo test -p e-agent --test pi_shared --locked -- checkpoints`: passed. The protocol peers exercised explicit and transport-triggered compaction from Pi, UTF-8 fragments of an oversized source record, a failed summary preserving input and binding, cold reopen into Antigravity, and return to a sealed Pi file receiving only its exact uncovered delta. This also caught valid Pi startup title metadata incorrectly rejecting a resumed switch candidate.
- `cargo test -p e-server --lib --locked context`: five passed. Includes full multibyte history and handoff admission setup beyond the old 256-record cap, stale checkpoint CAS rejection, fresh versus native-delta rendering, reopen, and Pi seal rejection on unchanged or compacted data. `cargo test -p e-server --lib --locked storage::tests`: 13 passed, including migrations, offline projections, application branches, and local snapshot links.
- `cargo test -p e-agent --test antigravity_native --locked -- managed` and `-- shared`: passed with ACP peers. The managed test uses the actual stdio MCP helper: pre-admission rejection, distinct result/argument review, stale and observer decisions, denial, revocation on controller transfer, byte-compatible paging, mismatched/spent grants, and no recursive capture. The unauthenticated peer receives no application MCP. `cargo test -p e-agent --test codex_native --locked -- shared-routes`: passed with protocol peers; exercises candidate cancellation, failure and source retirement.
- Terminal acceptance modules `pi-route,codex`: passed with staged binaries (`e-accept-WFbe74`). Installed Pi 1.10.0 used an isolated tool-free loopback completion for the checkpoint and an explicit terminal review to obtain a stored tool result. Installed Codex 0.172.0 completed two ordinary loopback turns. The evidence does not qualify hosted-model budgets or installed Antigravity. The independent isolated `agy` 1.5.22 probe from the first stage initialized ACP and returned `Authentication required` on session creation.
- `cargo test -p e-runtime --lib --locked tool_snapshot`: three passed, including immutable raw capture with the unchanged Preview projection. The oversized snapshot IPC regression also passed.
- `cargo test -p e-server --test architecture --locked`: 12 passed. Pi managed-target Node tests: two passed. Workspace Clippy passed with warnings; formatting, diff and Doco mechanical checks passed. Doco reports the pending tasks and blockers above.

```sh
CARGO_TARGET_DIR=target/context-accept node tools/accept.mjs --no-build --only pi-route,codex
node --test crates/e-server/tests/pi_managed_targets.test.mjs
```
