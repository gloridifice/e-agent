# Execution tasks

- [x] 1.1 Implement scoped policy and native review handling.
  - Acceptance: Migration fails closed; live policy covers pending parent and ordinary child operations.
- [x] 1.2 Connect both clients and verify contracts.
  - Dependencies: 1.1
  - Acceptance: Both clients can change defaults and overrides. Run scoped tests and workspace checks; document native limits.

- [ ] 1.3 Verify reversible native review, Pi tool-call interception and expiry, conflicting ACP evidence and parent handoff.
  - Acceptance: No automatic extension UI replies. Full accepts valid live ACP callbacks despite operand changes; Automatic and Manual reject conflicting evidence. Never grant expired, foreign, non-tool or persistent-only requests. Child decisions remain reachable after handoff. Rerun independent acceptance before integration.

- [x] 1.4 Repair initial terminal ownership and optional ACP evidence without interrupting useful work.
  - Acceptance: [ACP recovery scenarios 1–3](specs/acp-fallback.md#acceptance-scenarios). Keep Full one-time operation semantics and the stricter levels intact.
- [ ] 2.1 Requalify the combined candidate with S before mainline integration.
  - Dependencies: 1.3, 1.4
  - Acceptance: [ACP recovery scenario 4](specs/acp-fallback.md#acceptance-scenarios) and end-to-end ordinary tool work across both clients. Keep active.

## Verification

1.1: `cargo test -p e-server --lib permission` (3 passed), `cargo test -p e-runtime --lib session_client` (7 passed). The e-agent fixture binaries passed: `pi_shared receipts`, `codex_native permissions`, `codex_native shared-children`, `codex_native background`, `antigravity_native`, `cursor_native`, `claude_native`, `dsh_shared`. The shared ACP fixture checks the missing cwd and a pending approval released by restoring inheritance. Codex covers concurrent parent and child reevaluation and stale answers. `cargo fmt --all -- --check` passed. `cargo clippy -p e-server -p e-runtime --all-targets` passed with warnings; an additional `-D warnings` check stopped on runtime lints. No hosted credentials or live native agents were used.

1.2: Desktop and terminal all-target checks passed. `cargo test --locked -p e-tui --lib settings` (17 passed), `cargo test --locked -p e-tui --lib permissions_command` (1 passed), and `cargo test --locked -p e-desktop --bin e-desktop live::tests::` (8 passed). Hidden Desktop `--mock` at 1500×1000 confirmed a manual override survives changing the default from full to automatic, and restoring inheritance displays automatic. `cargo fmt --all --check` and `cargo clippy --locked --all-targets` passed (Clippy warnings). Independent acceptance pending.

1.3: `cargo test --locked -p e-server --test architecture --test dsh_acp` passed, including all 12 architecture checks. Reran the scoped tests above, `cargo fmt --all -- --check` and `cargo clippy --locked --all-targets` (warnings). Offline ACP peers confirmed location/diff-only reviews, advertised Auto selection and missing cwd behavior. An isolated Codex peer recorded native reviewer selection and an ordinary child approval after parent handoff. Real Pi 1.10.0 with a loopback model and isolated extension confirmed an actual Full read, Manual denial, no automatic answer to misleading extension text and a usable second confirmation after native expiry. No hosted inference, deployed bridge or real Codex sandbox enforcement was tested.

Revised ACP acceptance: the Antigravity IPC fixture checks the same command, multi-file and query substitutions under Automatic (cancel) and inherited Full (allow once). Cursor checks a changed native read title under Automatic. Broker tests cover Manual denial. All six backend fixtures listed above passed, as did architecture (12), Windows DSH ACP, permission (4), session client (7), TUI (17 + 1), Desktop live (8), workspace formatting and Clippy (warnings). Independent QA on 697458f found 67/72 passing; see 1.4 for the follow-up.

1.4: Windows, locked/offline builds. The `dsh_acp` and `antigravity_native shared` fixtures passed, including same-turn recovery after terminal and duplicate refusals, split input, and omitted line versus changed path. Replaying S's 697458f `matrix.sh` against the local portable server passed 72/72. `cargo test -p e-server --lib permission` (4), `--test architecture` (12), and `cargo fmt --all -- --check` passed. `cursor_native` passed its tool workflow but failed the separate workspace-trust process-exit assertion at `cursor_native.rs:266` twice, including a serial retry. No live providers.

Combined implementation check (f0babfc): replayed the unchanged 72-case IPC matrix against the assembled service, 72/72 passed. Antigravity shared, Windows DSH ACP, Codex permissions and child handoff, Pi receipts, broker and architecture checks passed. The Cursor fixture disconnected during history reopen when run alongside the matrix; the complete serial run and a second workspace-trust-only run passed without test changes. Recheck cleanup and reconnect timing independently. Formatting and all-target Clippy passed with lint warnings. This is not independent S acceptance.
