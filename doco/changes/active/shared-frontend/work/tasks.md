# Execution tasks

- [x] 1.1 Add the neutral frontend crate and connect both clients.
  - Design: [implementation](implement.md)
  - Acceptance: Cargo resolves the new workspace member for both clients without framework or server dependencies in the shared library.
- [x] 1.2 Share ANSI, command, JSON, language resolution and grammar highlighting.
  - Dependencies: 1.1
  - Acceptance: Both clients consume shared semantic results; exercise plain/colored/reset terminal runs, Unicode ranges, multiline commands, JSON, code and fallback. Preserve text, source copying, theme changes and TUI GPU policy.
- [x] 2.1 Extract the action registry and mapping engine, migrate TUI and define common and per-client configuration.
  - Dependencies: 1.1
  - Acceptance: Existing TUI maps, inheritance, disabled actions, conflicts, reload behavior and effective help remain correct. Verify client precedence and compatibility with both namespaces present.
- [x] 2.2 Route desktop application shortcuts and hints through the resolved mapping.
  - Dependencies: 2.1
  - Acceptance: Existing shortcuts and menu defaults remain usable, exact modifiers and focus ownership work, and help and hints reflect overrides.
- [x] 2.3 Implement the desktop core conversation actions.
  - Dependencies: 2.2
  - Acceptance: Test one-shot Esc, paging/follow in both list modes, top/end, normal and after-turn sends, pickers and help; native editing and modals keep priority.
- [x] 2.4 Deliver editable desktop keyboard settings.
  - Dependencies: 2.2
  - Acceptance: Find, capture, replace, disable, reset and persist bindings. Verify a conflict is rejected, successful edits apply live and reload, failures preserve file and active mapping, and common and terminal entries survive.
- [x] 3.1 Verify integration and synchronize current documents.
  - Dependencies: 1.2, 2.3, 2.4
  - Acceptance: Run relevant scoped tests, client builds/checks, formatting, Clippy and Doco validation. Review the final diff and report GUI evidence, unverified paths and any blockers. Document delivered behavior and boundaries only.

## Verification
- 1.1: `cargo tree -i e-frontend --workspace --depth 1`, `cargo tree -p e-frontend` and `cargo check -p e-desktop -p e-tui`: both clients resolve the independent library and compile.
- 1.2 / 2.1: `cargo test -p e-frontend --lib` (2), `cargo test -p e-tui --lib -- syntax:: ui::component::command ui::component::ansi ui::region::preview key_mapping model_marks quick_links help::` (69), `cargo test -p e-desktop -- content::code` (5) passed. Covered extended ANSI backgrounds, source-preserving Unicode/JSON/commands, syntax fallback, profiles, TUI inheritance, reload and routing.
- 2.2–2.4: `cargo test --locked -p e-desktop -- shortcuts content::code live::tests ui::completion` passed (15). An isolated GPUI test window drove actual key events through Settings, conflicting capture, save, old/new Help keys, model and effort pickers, repeated Esc, a decision, newline, idle and working sends and paging 24/90 rows. Temporary-file tests covered restart, disable, reset, stale writes and invalid reload. A local IPC peer checked ASAP and AfterTurn on the wire. No physical keyboard, OS IME or visible-window inspection.
- 3.1: `cargo check --locked --workspace`, `cargo check --locked -p e-tui --no-default-features`, `cargo build --locked -p e-agent -p e-desktop --bins`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked` (existing warnings), `git diff --check e08cf08` and `doco check shared-frontend` passed. Final scoped TUI run added `runtime::input terminal_output` (107 passed); `cargo test --locked -p e-server --test architecture -- workspace_has_two_cli e_tui_has_no_native_wire` passed (2). The architecture gate now distinguishes the existing Windows-only desktop clipboard dependency from the neutral library. Reviewed the workspace diff and pin. The desktop test uses GPUI's in-process test platform and a temporary fixture directory, not a real desktop session. Manual platform verification remains for review.
