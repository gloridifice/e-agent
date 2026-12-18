# Execution tasks

## 1. Shared contracts and configuration

- [x] 1.1 Define the provider, validated section collection, scoped settings and immutable snapshot types in `e-runtime`.
  - Design: [API and data model](implement.md#3-apis-and-data-model)
  - Acceptance: Provider filters precede content access, ordering is deterministic, duplicate IDs and oversized Unicode fail without panic, and required boundaries survive master off. [Scenarios 1–2](specs/prompt-injection.md#acceptance-scenarios)

- [x] 1.2 Implement the service settings owner, scoped reads and atomic patch effects with in-memory revisions.
  - Dependencies: 1.1
  - Acceptance: Missing settings use defaults. Concurrent edits to unrelated fields survive, conflicting or failed saves retain the effective state, identical saves do not invalidate a worker and restart restores only preferences. [Scenarios 1 and 3](specs/prompt-injection.md#acceptance-scenarios)

- [x] 1.3 Extend versioned session IPC for private preferences and frontend contributions in both clients and the service.
  - Dependencies: 1.2
  - Acceptance: Initial attach and reconnect identify the correct kind. Only validated, current controller contributions participate. No bodies leak into broadcast or history, no worker is started by configuration, and a detached submission keeps its frontend scope. [Scenarios 1, 4 and 6](specs/prompt-injection.md#acceptance-scenarios)

## 2. Registration and lifecycle

- [x] 2.1 Move backend and frontend guidance into their owning providers and compose snapshots on binding preparation.
  - Dependencies: 1.3
  - Acceptance: Verify real outgoing native envelopes with fixtures, including negotiated capabilities, the two independent background tools, guidance suppression, child exclusions, ACP slash handling, clean turn reuse and unchanged DSH WebSocket input. [Scenarios 1, 2 and 4](specs/prompt-injection.md#acceptance-scenarios)

- [x] 2.2 Add dispatch-time stale detection, callback draining, safe same-agent replacement and localized binding notices.
  - Dependencies: 2.1
  - Design: [refresh algorithm](implement.md#refresh-at-dispatch)
  - Acceptance: A dirty queued head cannot steer into old work or starve callbacks. Verify pause/resume, coalesced saves, agent switches, history handoff, cancellation, stale candidates and failure. One successful refresh produces one notice and one send. [Scenarios 4–6](specs/prompt-injection.md#acceptance-scenarios)

## 3. Native editors

- [x] 3.1 Add the localized Desktop settings page, two multiline inputs, switches, read-only built-in previews, draft handling and explicit Save.
  - Dependencies: 2.1
  - Acceptance: Verify both languages, compact layout, focus and scrolling, dirty dismissal, master-off retention and unsuccessful writes. Fixtures do not touch live state. No TUI field or SVG control appears. [Scenarios 1–3](specs/prompt-injection.md#acceptance-scenarios)

- [x] 3.2 Implement <code>/customprompt &lt;text&gt;</code> and <code>/customprompt --tui &lt;text&gt;</code> parsing, command completion, help and private persistence feedback.
  - Dependencies: 2.1
  - Acceptance: Both forms preserve multiline bodies and isolate writes. Invalid or missing input and attachments never fall through to a model. A successful common update is visible on Desktop. [Scenarios 1 and 3](specs/prompt-injection.md#acceptance-scenarios)

## 4. Delivery checks

- [x] 4.1 Verify the integrated change and synchronize delivered architecture, configuration, interaction, presentation and runtime contracts.
  - Dependencies: 2.2, 3.1, 3.2
  - Acceptance: Exercise [all six scenarios](specs/prompt-injection.md#acceptance-scenarios) across both clients using scoped Rust tests, adapter fixtures and hidden Desktop checks. Follow the testing guide for workspace formatting and Clippy. Run `doco check prompt-injection-management`. Record evidence and explicit deferrals below; do not claim unsupported native coverage.

## Verification

Windows, 2026-12-18. Rust commands used locked dependencies.

- Scopes and controls (1–2): five runtime checks covered registration, UTF-8 limits and native delivery helpers. Five service checks covered merged edits, a real `ConfigEdit` lock denial, conflicting drafts, local revision isolation, disabled guidance, controller selection and private replay. The Claude IPC fixture read common settings as Desktop, rejected an observer save, transferred control during preparation, disconnected the original TUI and checked both resulting native initialization payloads. Desktop chart suppression kept image guidance. Codex checked independent-session guidance without Pi command guidance and child exclusion.
- Editing (3): 15 TUI command, parser and catalog tests; four terminal workspace and eight Desktop live-client tests passed. Hidden `--mock` at 1500×1000 and 910×640, scale 1.25: Chinese and English labels, multiline Unicode input, scoped editors, chart toggle, Save/reopen, disabled controls, discard confirmation, compact scrolling and template preview. A 4,023-byte draft remained editable after rejection. The file-lock failure was tested at the service boundary, not simulated in the hidden window.
- Reuse and drain (4–5): `pi_shared` exercised paused command results, explicit resume, receipt before replacement and a single subsequent input with refreshed prompt file and historical reference. `claude_native` checked two edits during approval, one refresh with a local notice, clean binding reuse and no-op save. `codex_native`, `antigravity_native`, `cursor_native` and `dsh_shared` passed. `e-server --test dsh_acp` initially exposed history being added after cancellation. Restricted that handoff to a settled prompt refresh, and verified both cancellation and refresh on the native wire. WebSocket DSH kept its ordinary input.
- Races and failure (6): `claude_native` forced a rejected startup and a superseded candidate, cancelled the failed input, then verified one explicit retry. The Codex failed-handoff case preserved the source with no candidate dispatch. Four binding and eligibility checks exercised uncertain retirement, cleanup holds and control fences. The terminal trace initially exceeded the Windows debug test stack; boxing the joined test futures fixed it. All four workspace cases passed on the default stack.
- Isolated live acceptance by model `s` used the installed Pi 1.10.0 (codemaker/deepseek-flash) and Codex 0.178.0 (openai/gpt-6-luna, low) through the real terminal and service during implementation. Pi startup and the Codex turn/start `additionalContext` field showed common then TUI text. Five valid turns checked clean Pi reuse, lazy replacement, coalesced Codex edits, persistence, empty `--tui` usage and absence of refresh notices and new markers in application history. Codex history viewing did not launch a worker. Two earlier Pi inputs were rewritten by Git Bash and excluded from the valid cases; the corrected run used literal bracketed paste. No other provider or live Desktop inference is claimed. Final adapter and race checks used deterministic peers.
- `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets` (warnings), `git diff --check` and the focused checks above passed. Updated architecture, configuration, interaction, presentation and runtime contracts. No SVG work or WebSocket protocol change.
