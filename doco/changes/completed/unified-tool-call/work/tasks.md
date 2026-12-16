# Execution tasks

- [x] 1.1 Establish the shared typed observation and projection boundary
  - Design: [implementation](implement.md)
  - Acceptance: Typed call, shell, result and scoped lifecycle project stable compact data, preserving unknowns and existing specialized evidence. [A1–A2](specs/tool-observations.md#common-projection).
- [x] 2.1 Route all supported native tool paths through the common layer
  - Dependencies: 1.1
  - Acceptance: Pi, Codex, Antigravity, Claude, Cursor and both DSH paths translate evidence, not common UI labels. Adapter fixtures demonstrate equivalent projection, partial updates and isolation without changing backend authority. [A1–A2](specs/tool-observations.md#common-projection).
- [x] 2.2 Connect snapshots, durable facts, retrieval and handoff
  - Dependencies: 1.1
  - Acceptance: Typed metadata survives reopen and supports operation/shell search on the existing endpoints. Legacy reads, private fields and grants stay compatible. [A3–A4](specs/tool-observations.md#storage-and-continuity).
- [x] 3.1 Verify consumers and synchronize delivered contracts
  - Dependencies: 2.1, 2.2
  - Acceptance: Focused frontend and server regressions, storage, architecture, formatting, Clippy and Doco checks are recorded; current documents describe only delivered behavior. [A1–A4](specs/tool-observations.md).
- [x] 4.1 Independently accept the implementation and verify combined conversation handoff
  - Dependencies: 3.1
  - Acceptance: Independent review and executed evidence cover [A1–A4](specs/tool-observations.md), including joint checkpoint, retrieval and handoff behavior with doco:conversation-context-handoff. Resolve integration regressions before completion.

## Verification

- Final combined run after correcting the five [independent findings](independent-acceptance.md#combined-tree-review-and-corrective-verification): `cargo test --locked -p e-server --lib -- large_generated_image tool history context storage::tests backends::dsh::bridge backends::pi::adapter` passed 104 tests. Architecture (12) and Windows DSH ACP passed. `cargo test --locked -p e-agent --test pi_shared --test codex_native --test antigravity_native --test cursor_native --test claude_native --no-fail-fast` passed after correcting the Codex workspace mismatch fixture. Workspace formatting, diff checks and Clippy (warnings) passed. See [joint evidence](independent-acceptance.md#joint-verification-against-the-original-findings) for A1–A4. The independent review covered A1–A4; the implementing session performed the red/green verification and final regression run.

Implementation: `03a6cac`, `feb29a0`, `25c2145`. Verification on Windows with local protocol fixtures, not live provider accounts:

- A1–A2: `cargo check -p e-runtime -p e-server -p e-tui` passed. `cargo test -p e-server --lib -- tool history context backends::dsh::bridge backends::pi::adapter` passed 88 tests, including nested dispatch, file changes, sparse calls and Pi replay. A DSH mutation containing `[exit code: 7]` first reproduced a false failure; after removing output-based inference it passed. The final `-- tool history context shell_tools` selection passed 26 tests including unknown, explicit custom, Pwsh and PowerShell identities.
- A1–A2: `cargo test -p e-server --test architecture --test dsh_acp` passed 12 architecture checks and the Windows ACP fixture. `cargo test -p e-agent --test antigravity_native --test codex_native --test claude_native` and `cargo test -p e-agent --test cursor_native` passed. Cursor initially disconnected on immediate reattach after process cleanup; the full standalone rerun passed, including reopen and handoff. No retry or settlement policy was changed.
- A3–A4: The server selection covers lease reopen, agent switch, shell filtering before pagination, legacy upgrade/export and snapshot write failure. `cargo test -p e-agent --test antigravity_native -- managed` passed MCP failed-command search, grant scope, spent/expired reads and exclusion of retrieval itself. `cargo test -p e-agent --test pi_shared -- checkpoints` passed: after compaction, a failed Bash command reached the next agent once with the same ID after restart and neither private marker. Independent combined acceptance remains in 4.1.
- Consumers: `cargo test -p e-tui -p e-runtime --lib -- tool preview` passed 76 TUI and 3 runtime tests. `cargo test -p e-desktop -- snapshots_attach gallery_follows restored_read` passed 3 tests. `node --check` on the [Pi companion](../../../../../crates/e-server/src/backends/pi/subagents.mjs), `cargo fmt --all --check`, `git diff --check`, `cargo clippy --workspace --all-targets` (warnings), and `doco check unified-tool-call` passed. The change remains active.
