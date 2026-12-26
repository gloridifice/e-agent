# Execution tasks

- [x] 1.1 Provide native avatar and shared card shell
  - Design: [implementation](implement.md)
  - Acceptance: Five shapes, eight stable tones and all poses work at sidebar and chat sizes.

- [x] 2.1 Integrate explicit local attachment references and Bot transcript presentation
  - Design: [implementation](implement.md)
  - Dependencies: 1.1
  - Acceptance: Eligible files render cards and previews; ordinary Markdown and unauthorized resources retain safe behavior.

- [x] 3.1 Verify delivery and synchronize current contracts
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: Run scoped parsing/resource tests including negative cases and desktop checks; verify native fixtures with mixed content in both themes. Update presentation for delivered behavior. Integration owner supplies Desktop prompt guidance.

- [x] 4.1 Project repeated session references as stable chronological rows
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: Keep independent history keys, including consecutive dispatches, through older page prepends. Exclude foreign, visitor and ordinary text matches. Preserve existing attachment behavior.

## Verification
- `cargo test --locked -p e-client --lib -- workspace_bot` passed: 68 distinct links, a repeated live update, matching plain text, foreign owner and remote negative controls. `cargo test --locked -p e-desktop --bin e-desktop -- workspace_bot native_commands_use_the_advertising_pi_binding content::links:: --test-threads=1` passed 17 tests. Independent visual acceptance stays with the Desktop change.
- `cargo test --locked -p e-desktop --bin e-desktop content::links::documents`: 2 passed on Windows. Running the same test binary with `content::links:: --test-threads=1` passed all 13 link, resource and gesture tests. The Unix symlink test was not run on Windows.
- Isolated `--hidden --fixture` with the desktop-hidden-test launcher, disposable workspace, state and configuration, 2400 × 1600 at 2×: inspected Ferra and Light mixed replies. Verified a spaced filename from disk rather than the link label, two paper cards, missing-link fallback, ordinary link, separate inline gallery, text and PNG hover panels, context menu, and Bot timeline suppression with the error still visible. Switching to the ordinary session restored thinking, tool and Preview. PID and hidden status matched; closed all clients.
- In a second isolated fixture, inspected the five silhouettes and eight-color picker, then eight project rows with seven expressions at 2280 × 2188 and the chat header after selecting a working session. Reduced motion retained the poses.
- The integrated `cargo build --locked -p e-agent -p e-desktop --bin e-server --bin e-desktop` and `cargo test --locked -p e-desktop --bin e-desktop -- content::links::` filter passed (14 link tests). The grouping test covered adjacent deliveries, paragraph breaks, ordinary links, images and missing files. Desktop prompt guidance includes the explicit attachment form.
- Verification: independent hidden Windows fixtures in Ferra and Light showed two columns when wide, one when narrow and no grouping across prose. PNG and JPEG cards showed the source patterns without hovering; ZIP used the zipped folder and MD/TXT used folded paper. Invalid images and disabled thumbnails fell back to a glyph without changing inline Markdown images. Opened the image viewers, previewed text and checked repaint after scrolling and switching sessions. Did not launch the system file manager. The [presentation contract](../../../../specs/presentation.md) describes the delivered artwork and grouping.
- `cargo fmt --all --check` and `git diff --check` passed.
