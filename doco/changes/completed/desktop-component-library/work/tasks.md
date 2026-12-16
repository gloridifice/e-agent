# Execution tasks

- [x] 1.1 Establish the shared package library and record mock references.
  - Design: [implementation](implement.md)
  - Acceptance: Current mock screenshots are available locally; app and example can consume one theme, font and asset source.
- [x] 2.1 Extract common actions, fields, surfaces, layout and icon controls.
  - Acceptance: Desktop and conversation use the shared appearance without transferring click or focus policy.
- [x] 2.2 Extract settings forms, toggles, choices, labels and dialogs.
  - Acceptance: Settings and voice use the controls with their respective layouts and callbacks.
- [x] 2.3 Separate motion, highlights and handles from session effects.
  - Acceptance: Reusable effects work without Desktop; no new ownership of domain or drag state.
- [x] 2.4 Extract menu, shortcut and popup presentation.
  - Acceptance: Completion, menu and shortcut controls share visual APIs, retaining native activation and dismissal.
- [x] 3.1 Integrate all families, badges and status visuals into the desktop and interactive example.
  - Dependencies: 1.1, 2.1, 2.2, 2.3, 2.4
  - Acceptance: The example builds and operates independently, exercising production controls, presets, zoom and motion.
- [x] 4.1 Review visuals, fix regressions, document and verify delivery.
  - Dependencies: 3.1
  - Acceptance: Compare representative mock captures, inspect the gallery, run targeted tests, formatting, Clippy and Doco checks; document the shared boundary and launch command. Leave the example open.

## Verification
- `cargo build --locked -p e-desktop --bin e-desktop --example components` passed. The binary and example share the same library; component sources do not depend on the binary's UI or service state.
- Compared local Cutty captures from 3a9aa0d and the integrated mock: home, file menu, model picker, general, appearance, input, shortcuts, voice and terminal. Inspected differences including timer text, animated indicators and hover/selection transitions. Shortcuts used a scaled baseline. No visible layout regression remained.
- Inspected all five gallery sections. Exercised action feedback, enabled/disabled controls, choice state, searchable select, popup, dialog, language, Ferra/Dark/Light, zoom, compact navigation and reduced motion. Shared the search frame and select styling, restored navigation text edges, and added input change and Escape handling. Screenshots remain local under `target/visual/`, not tracked fixtures.
- `cargo test --locked -p e-desktop --bin e-desktop -- ui::menus::settings::shortcuts::tests content::links::tests ui::terminal::tests::session_panels` passed 26 tests. The keyboard test initially used the old six-page wrap distance; it now traverses the current seven-page list in reverse and retains the target assertion. `cargo test --locked -p e-desktop --lib theme::tests` passed one test.
- `cargo fmt --all --check`, `cargo clippy --locked --all-targets` and `cargo clippy --locked -p e-desktop --all-targets --no-deps` succeeded; the latter reports the existing argument-count warning in content.rs. Updated the architecture boundary, style and development guides. No protocol, storage or interaction contract changed.
