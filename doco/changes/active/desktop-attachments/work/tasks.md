# Execution tasks

- [x] 1.1 Implement imports, preferences, draft and history UI.
  - Acceptance: Clipboard and file attachments have stable references and image-only preview.
- [x] 1.2 Integrate submission and acknowledgement.
  - Acceptance: Preserve edits and failures; restore authorized local cards.
- [x] 2.1 Update contracts and verify.
  - Dependencies: 1.1, 1.2
  - Acceptance: Run scoped regression checks, format, lint and exercise fixtures.

- [x] 2.2 Experiment with overlapping draft cards and file silhouettes.
  - Acceptance: Reserve space below active tasks, lift and straighten on hover, distinguish archives from paper, and scroll dense decks without changing sent messages.
  - Verification: `cargo build --locked -p e-desktop`, `cargo test --locked -p e-desktop attachments::` (1 passed), `cargo fmt -p e-desktop --check` and `git diff --check` passed. A local Windows fixture seeded the normal import path with five mixed attachments and two simulated child tasks. Checked hover, viewer, repeat insertion, removal and horizontal scrolling with 25 cards. The fixture-only preload was removed before the production rebuild.

- [x] 2.3 Compare flat GPU presentation with a single CPU-tilted thumbnail.
  - Acceptance: Keep angles stable on hover, reuse one texture per photo, cache sheet artwork by angle and avoid transient loading text in the draft.
  - Verification: Inspected both Windows fixture windows at rest and on hover with identical files. An isolated debug timing run over the three demo photos (15 warmed samples per mode, excluding GPU upload) measured median preparation of 65 ms flat and 102 ms tilted. Rebuilt without the temporary fixture preload; desktop formatting, the scoped `attachments::` test and `git diff --check` passed.

- [x] 2.4 Share the attachment deck between drafts and sent messages.
  - Acceptance: Show sent cards behind their bubble, reuse resident textures on send and keep preview without draft actions. Move labels with their card on hover. Use 225 ms draft entry and exit, with entry starting at zero opacity once ready. Provide independent rotation and badge alignment preferences, both on by default.
  - Verification: In the Windows fixture, three photos kept the same GPUI image IDs from draft through send, with three total thumbnail preparations. Checked all four appearance combinations, sent hover and image viewing. After removing temporary logging and import seeding, reopened the fixture with its saved preferences and the receipt from that send. The restored cards respected the saved switches. The locked desktop build, nine scoped tests, workspace formatting, workspace Clippy and `git diff --check` passed; Clippy warnings were outside e-desktop.

## Verification

- `cargo build --locked -p e-desktop`, `cargo test --locked -p e-desktop` (27 passed), and `cargo test --locked -p e-agent --bin e clipboard_rgba_encodes_as_png` (1 passed). Coverage includes attachment-only mappings, repeated indices, trusted history, missing files and shared preference edits.
- `cargo fmt --all --check`, `git diff --check` and `cargo clippy --locked --workspace --all-targets` passed; existing warnings outside e-desktop remain.
- Windows isolated mock: inspected Input settings and used synthetic GPUI clipboard items through the context paste action without overwriting the user's clipboard. Verified mixed image/TXT cards, repeat insertion, viewer, removing all references without renumbering, attachment-only send and reopening the tab. Removed the temporary clipboard substitution and rebuilt. Physical clipboard, external drag/drop and live agent file access were not tested.
