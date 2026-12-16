# Execution tasks

- [x] 1.1 Separate model context from public history and preserve finalized text
  - Acceptance: Long chronological records survive reopen and model delivery; offline projection limits remain separate.
- [ ] 1.2 Connect candidate and resumed dispatch to qualified coverage and bound the combined prompt
  - Dependencies: 1.1
  - Acceptance: Fresh context and native deltas are exact, stale continuations fall back safely, and capacity failure preserves the source and input.
  - Blocked: Pi has a persisted file seal and rejects compacted checkpoints for reuse. Codex still lacks an exact native head check; a late Pi checkpoint change refuses the send rather than restarting the candidate. Antigravity cannot restore text already clipped by its native adapter projection. Transport preflight is not a model-window assessment.
- [ ] 2.1 Expose authorized paged history search and reads on all routed agent transports
  - Dependencies: 1.1
  - Acceptance: An admitted agent can discover and retrieve its conversation records. Raw immutable snapshots require authorization; wrong bindings and conversations cannot read them, and retrieval calls do not feed the record store.
  - Blocked: No separate controller grant or raw snapshot paging is implemented; linked snapshot fields report permission required. Installed Antigravity requires credentials for a live ACP session; fixture behavior is not live agent qualification.
- [ ] 3.1 Produce and reuse a verified durable conversation compaction checkpoint
  - Dependencies: 1.2
  - Acceptance: Explicit and real capacity-triggered compaction retain complete recent turns, fit the actual route, survive reopen, and fail without dispatch or data loss.
  - Blocked: Effective pre-run token accounting and verified native summary coverage are not available across the three targets. The application summarizer, complete-turn checkpoint writer, and explicit application compaction control are not implemented.
- [ ] 4.1 Run acceptance and synchronize current contracts
  - Dependencies: 1.1, 1.2, 2.1, 3.1
  - Acceptance: Scoped regression tests, installed backend evidence, formatting and Clippy; current docs describe delivered contracts only.

## Verification

- `cargo test -p e-server --lib context --locked`: five passed, including a reopened 264-record transcript with exact multibyte text, bounded transport refusal, Pi stale/compacted seal rejection, and private text access. `cargo test -p e-server --lib storage::tests --locked`: 13 passed, including v11/v16 migration, branch and offline projections.
- `cargo test -p e-agent --test antigravity_native --locked -- shared` and `-- managed`: passed with ACP fixtures. After integration with default personal OAuth delegation, the managed fixture starts the actual stdio MCP helper, verifies pre-admission denial, then searches and reads the admitted record. The shared fixture confirms no application tools without personal OAuth. `cargo test -p e-agent --test codex_native --locked -- shared-routes`: passed; exercises candidate cancellation, failure and source retirement with protocol peers.
- `cargo build --locked -p e-agent --bins`: passed. The initial terminal runner could not start binaries from the Cargo profile in an isolated Windows home (`missing development data directory`). Running copied binaries from a staging directory without Cargo profile markers passed for the `pi-route,codex` modules (evidence `e-accept-Jk8bYz`). Installed Pi 1.10.0 executes search and read against the service; installed Codex 0.172.0 exposes both tools to the loopback model and completes two ordinary turns. This does not establish installed cross-agent reuse, hosted-model capacity, or a live Antigravity tool call.
- `agy` 1.5.22 isolated ACP probe: v1 initialize succeeded; session creation returned `Authentication required`. Native compaction and budget findings are recorded in [implementation](implement.md).
- `cargo test -p e-server --test architecture --locked`: 12 passed. The Pi managed-target Node test: two passed. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked` (warnings, no errors), and `git diff --check`: passed. Current docs describe only delivered behavior.

```sh
CARGO_TARGET_DIR=target/context-accept node tools/accept.mjs --no-build --only pi-route,codex
node --test crates/e-server/tests/pi_managed_targets.test.mjs
```
