# Execution tasks

- [x] 1.1 Implement imports, preferences, draft and history UI.
  - Acceptance: Clipboard and file attachments have stable references and image-only preview.
- [x] 1.2 Integrate submission and acknowledgement.
  - Acceptance: Preserve edits and failures; restore authorized local cards.
- [x] 2.1 Update contracts and verify.
  - Dependencies: 1.1, 1.2
  - Acceptance: Run scoped regression checks, format, lint and exercise fixtures.

## Verification

- `cargo build --locked -p e-desktop`, `cargo test --locked -p e-desktop` (27 passed), and `cargo test --locked -p e-agent --bin e clipboard_rgba_encodes_as_png` (1 passed). Coverage includes attachment-only mappings, repeated indices, trusted history, missing files and shared preference edits.
- `cargo fmt --all --check`, `git diff --check` and `cargo clippy --locked --workspace --all-targets` passed; existing warnings outside e-desktop remain.
- Windows isolated mock: inspected Input settings and used synthetic GPUI clipboard items through the context paste action without overwriting the user's clipboard. Verified mixed image/TXT cards, repeat insertion, viewer, removing all references without renumbering, attachment-only send and reopening the tab. Removed the temporary clipboard substitution and rebuilt. Physical clipboard, external drag/drop and live agent file access were not tested.
