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
- [ ] 3.1 Produce and reuse a verified durable conversation compaction checkpoint
  - Dependencies: 1.2
  - Acceptance: Explicit and real capacity-triggered compaction retain complete recent turns, fit the actual route, survive reopen, and fail without dispatch or data loss.
  - Delivered: Explicit <code>/compact conversation</code> on Pi and automatic compaction for a confirmed transport overflow when switching from Pi. The isolated inference path receives the complete covered prefix, batches larger records without truncation, checks the prospective destination payload, and commits with compare-and-replace on the leased source.
  - Blocked: No qualified pre-admission model-token budget or equivalent effective head is available on all routed backends. No qualified tool-free generation route is available when the source is not Pi. Transport fit is not model-window fit. See [pending qualification](implement.md#pending-qualification).
- [ ] 4.1 Run acceptance and synchronize current contracts
  - Dependencies: 1.1, 1.2, 2.1, 3.1
  - Acceptance: Scoped regression tests, installed backend evidence, formatting and Clippy; current docs describe delivered contracts only.
  - Blocked: Installed Antigravity ACP requires authentication for a live session. The OAuth and native review path was exercised with a controlled peer, not a credentialed installation. Model-window automation has not reached acceptance.

## Verification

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
