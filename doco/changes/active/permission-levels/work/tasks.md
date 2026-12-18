# Execution tasks

- [x] 1.1 Implement scoped policy and native review handling.
  - Acceptance: Migration fails closed; live policy covers pending parent and ordinary child operations.
- [x] 1.2 Connect both clients and verify contracts.
  - Dependencies: 1.1
  - Acceptance: Both clients can change defaults and overrides. Run scoped tests and workspace checks; document native limits.

- [ ] 1.3 Have S independently verify live policy changes and request ownership on the combined candidate.
  - Acceptance: Live policy changes preserve request ownership. No automatic replies to questions, extension confirmations, authentication, trust or persistent grants.
  - Exercise Codex and Antigravity native review, then switch back to Manual before the next turn. Verify the native reviewer is restored and no dispatched operation is replayed.
  - With isolated Pi and a loopback model, check Full tool execution, Manual refusal, extension confirmations and expiry. Reject stale replies and complete another operation on the same binding.
  - Change the default, override and restore inheritance with parent and ordinary child requests pending. Verify reevaluation while detached and that only the current controller can answer after handoff.

- [x] 1.4 Repair initial terminal ownership and optional ACP evidence without interrupting useful work.
  - Acceptance: [ACP recovery scenarios 1–3](specs/acp-fallback.md#acceptance-scenarios). Keep Full one-time operation semantics and the stricter levels intact.
- [ ] 2.1 Obtain an independent S verdict for the combined candidate.
  - Dependencies: 1.3, 1.4
  - Acceptance: S reports Go for both the approval workflows below and the boundary checks in doco:execution-boundaries 2.1.
  - Use a clean, separate worktree at the exact candidate commit, disposable homes and workspaces, and local peers or loopback models. Record the commit, versions, commands, evidence paths, failures and Go/No-go verdict outside the worktree. The implementation team's 72/72 replay is not sign-off.
  - Rerun all 72 IPC cases from the 697458f assessment. Require 72/72, including the five former failures: initial DSH completion, missing initial input, later cwd, and omitted Antigravity line numbers in Automatic and Manual. Check missing cwd, conflicting operands, terminal ID reuse, cancellation and persistent-only options against the [ACP scenarios](specs/acp-fallback.md#acceptance-scenarios).
  - Repeat Cursor workspace trust and history reopen both serially and alongside the matrix. Confirm launcher and descendant exit before trust review, then reconnect without losing history. Investigate any recurrence; a serial pass alone does not resolve a concurrent failure.
  - Run ordinary tool work in Desktop and TUI. Verify default Full needs no extra prompt, both clients see the same settings, overrides survive default changes, and inheritance, approval and denial work after reconnect.
- [ ] 2.2 Verify the integration result before merging into `master`.
  - Dependencies: 2.1
  - Acceptance: The resolved tree passes joint regression without losing either branch's behavior or uncommitted main-checkout changes. Resolve the Desktop menu conflict on an integration branch and verify permissions alongside setup, context menus, completion and shortcut handling.
  - Repeat affected client and service workflows, architecture checks, formatting and Clippy on the resolved tree. Return any behavioral changes to S for requalification. Do not merge with unresolved failures or complete or archive either change as part of this handoff.

## Verification

1.1: `cargo test -p e-server --lib permission` (3 passed), `cargo test -p e-runtime --lib session_client` (7 passed). The e-agent fixture binaries passed: `pi_shared receipts`, `codex_native permissions`, `codex_native shared-children`, `codex_native background`, `antigravity_native`, `cursor_native`, `claude_native`, `dsh_shared`. The shared ACP fixture checks the missing cwd and a pending approval released by restoring inheritance. Codex covers concurrent parent and child reevaluation and stale answers. `cargo fmt --all -- --check` passed. `cargo clippy -p e-server -p e-runtime --all-targets` passed with warnings; an additional `-D warnings` check stopped on runtime lints. No hosted credentials or live native agents were used.

1.2: Desktop and terminal all-target checks passed. `cargo test --locked -p e-tui --lib settings` (17 passed), `cargo test --locked -p e-tui --lib permissions_command` (1 passed), and `cargo test --locked -p e-desktop --bin e-desktop live::tests::` (8 passed). Hidden Desktop `--mock` at 1500×1000 confirmed a manual override survives changing the default from full to automatic, and restoring inheritance displays automatic. `cargo fmt --all --check` and `cargo clippy --locked --all-targets` passed (Clippy warnings). Independent acceptance pending.

1.3: `cargo test --locked -p e-server --test architecture --test dsh_acp` passed, including all 12 architecture checks. Reran the scoped tests above, `cargo fmt --all -- --check` and `cargo clippy --locked --all-targets` (warnings). Offline ACP peers confirmed location/diff-only reviews, advertised Auto selection and missing cwd behavior. An isolated Codex peer recorded native reviewer selection and an ordinary child approval after parent handoff. Real Pi 1.10.0 with a loopback model and isolated extension confirmed an actual Full read, Manual denial, no automatic answer to misleading extension text and a usable second confirmation after native expiry. No hosted inference, deployed bridge or real Codex sandbox enforcement was tested.

Revised ACP acceptance: the Antigravity IPC fixture checks the same command, multi-file and query substitutions under Automatic (cancel) and inherited Full (allow once). Cursor checks a changed native read title under Automatic. Broker tests cover Manual denial. All six backend fixtures listed above passed, as did architecture (12), Windows DSH ACP, permission (4), session client (7), TUI (17 + 1), Desktop live (8), workspace formatting and Clippy (warnings). Independent QA on 697458f found 67/72 passing; see 1.4 for the follow-up.

1.4: Windows, locked/offline builds. The `dsh_acp` and `antigravity_native shared` fixtures passed, including same-turn recovery after terminal and duplicate refusals, split input, and omitted line versus changed path. Replaying S's 697458f `matrix.sh` against the local portable server passed 72/72. `cargo test -p e-server --lib permission` (4), `--test architecture` (12), and `cargo fmt --all -- --check` passed. `cursor_native` passed its tool workflow but failed the separate workspace-trust process-exit assertion at `cursor_native.rs:266` twice, including a serial retry. No live providers.

Combined implementation check (f0babfc): replayed the unchanged 72-case IPC matrix against the assembled service, 72/72 passed. Antigravity shared, Windows DSH ACP, Codex permissions and child handoff, Pi receipts, broker and architecture checks passed. The Cursor fixture disconnected during history reopen when run alongside the matrix; the complete serial run and a second workspace-trust-only run passed without test changes. Recheck cleanup and reconnect timing independently. Formatting and all-target Clippy passed with lint warnings. This is not independent S acceptance.

Implementation follow-up (Windows, isolated homes and local peers): immediately attaching on a negotiated connection after both fixture processes exited reproduced the history disconnect in 3/4 serial and 8/12 concurrent runs. After fencing retirement, 24/24 stressed reopens passed. A separate trust failure caught a descendant handle still unsignaled after job accounting reached zero. With member handles checked as well, 800 trust challenges and five larger process trees passed, without changing the fixture assertions or cleanup deadline. The complete `cursor_native` fixture passed once serially and twice alongside three runs of the reconstructed ACP matrix (72/72 each, not the original 697458f script). The malformed session-ID regression failed before the reader fix and passed afterward; IPC confirmed Manual fallback and rejection of edits without rewriting the file. Scoped server `permission` (4), `shared_session::` (12), architecture (12), formatting and library Clippy (existing warnings) passed. Evidence: implementation.md and tree-*.log in the external permission-evidence-c2f7203/A directory. Independent acceptance remains open.
