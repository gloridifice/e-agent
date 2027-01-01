# Execution tasks

- [x] 1.1 Verify baseline and review the design against real admission, recovery and projection paths.
  - Acceptance: Resolve cross-audit findings before code changes.
- [x] 2.1 Deliver admission-scoped, typed local recovery notices without changing history selection or native reuse.
  - Dependencies: 1.1
  - Acceptance: Real handoff contents drive the notice once; plain compaction and full/native continuation do not announce fallback.
- [x] 2.2 Localize Desktop and TUI messages and synchronize presentation guidance.
  - Dependencies: 2.1
  - Acceptance: Seven languages support summary, counted and uncounted gaps without parsing server prose.
- [x] 3.1 Verify scoped service scenarios, clients, translations and documents.
  - Dependencies: 2.1, 2.2
  - Acceptance: Record actual outcomes and resolve blockers before completion.

## Verification
1.1: Cross-review with m identified protocol compatibility, stale test waits and write-retry risks. Checked actor, transcript and visitor paths; incorporated admission, IPC and verification constraints. Baseline pi_shared checkpoints and node tools/accept.mjs --only pi-route,codex --no-build passed with the premature notices visible.

2.1: `cargo test --locked -p e-agent --test pi_shared --` with `checkpoints`, `resume` and `controls` passed. The service reported three then four retained turns for capacity-limited transfers, a summary to Codex and one notice after Pi echo. Verified native continuity and full history were silent. Scoped `e-server` history::context (2), remote projection (7), architecture (13) and `e-runtime` local IPC tests (7) passed.

2.2: `cargo check --locked -p e-desktop` and `cargo test --locked -p e-tui --lib i18n::tests` (4) passed. Compared the three recovery texts and count placeholders across all seven Desktop/TUI locales with Node. No graphical Desktop session was driven. Updated the local protocol and presentation specs.

3.1: The revised `pi-route` check caught the old checkpoint notice on the baseline binaries. `node tools/accept.mjs --only pi-route,codex --no-build` passed with the fixed binaries and isolated loopback models. `cargo fmt --all --check`, `git diff --check` and `cargo clippy --locked --all-targets` scoped to e-agent-store, e-agent, e-desktop, e-runtime, e-server and e-tui passed (Clippy warnings remain).
