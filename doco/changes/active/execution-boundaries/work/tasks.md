# Execution tasks

- [x] 1.1 Replace the child-specific launch contract and migrate adapters, normal callers and fixtures.
  - Acceptance: [Scenarios 1–3](specs/execution.md#acceptance-scenarios); Codex enforces and confirms the boundary, Pi uses one lifecycle, Claude checks tool exposure and unsupported combinations cannot launch unbounded.
- [x] 1.2 Integrate the opt-in managed-task selection and capability checks across both bridges and task admission.
  - Dependencies: 1.1
  - Acceptance: [Scenarios 1 and 4](specs/execution.md#acceptance-scenarios), including refusal followed by a normal request without loss of the parent.
- [ ] 2.1 Synchronize delivered contracts, verify the assembled candidate and obtain independent S acceptance.
  - Dependencies: 1.1, 1.2
  - Acceptance: [Scenario 5](specs/execution.md#acceptance-scenarios), plus doco:permission-levels acceptance, before integration. Keep both packages active.

## Verification
- 1.1 Verification: `cargo test --locked --offline` passed for e-agent `--test codex_native -- permissions`, `--test pi_shared -- read-only`, `--test pi_shared -- receipts`, `--test claude_native`, and e-server `--test architecture`, `--lib backends::codex::policy`, `--lib backends::pi::process`. The Antigravity fixture compiled (`--no-run`). `cargo fmt --all --check` and scoped `cargo clippy --locked --offline -p e-runtime -p e-server --all-targets` passed with existing lint warnings.
- Windows isolated CLI checks with loopback models (verified.log in the external execution-boundaries-check directory): Codex 0.178.0 read the exact image bytes, blocked a write without creating a file, and settled a second turn for both ReadOnly and WorkspaceWrite narrowed to ReadOnly. The peer verified actual workspace-write policy on the wire and rejected widened echoes. Pi 1.10.0 exposed only read/grep/find/ls, read a sentinel, and settled two turns. Claude tool selection and rejection of broader initialization were peer-tested only; installed 2.1.330 is not the qualified conversation version. Unsupported factory requests failed locally. Independent acceptance remains pending.
- 1.2 Verification: Pi schema reload, `pi_shared -- receipts`, `codex_native -- shared-children` and `-- shared-mcp` passed. Peers exercised default admission, read-only, a workspace-write request narrowed to read-only on the turn and in the callback, a changed limit on a duplicate call, worktree rejection, malformed input and unsupported targets. A Windows TUI run with Pi 1.10.0 and a loopback model confirmed the parent could still read after an unsupported request. The restricted child read a sentinel, could not call write or Bash, returned its result and left the parent usable for another turn. Architecture (12), formatting and all-target Clippy passed with lint warnings. Independent S verification remains open.
