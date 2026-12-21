<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=2026-12-13T11:08:31Z archived-at=2026-12-21T07:29:59Z -->
# Remove the TUI graphics dependency cycle

## Purpose
A file-link gesture calls back into ui, closing a large cycle through app. The architecture gate fails even on the baseline.

## Scope and acceptance
- Move low-level graphics suppression to a neutral owner and remove remaining real back edges as needed. Preserve link interaction, overlays, clipping, public call behavior and graphics opt-in.
- Pass the unmodified e-server architecture test and relevant e-tui rendering or link checks. Do not add scanner exclusions, relax the graph or redesign the UI.

## Result
File-link overlays now use terminal graphics suppression directly, preserving the public UI entry point. The unchanged architecture gate also exposed two leaf violations: the renderer now owns transcript syntax requests, and a login leaf owns the existing MCP authorization link shortcuts and hints. Provider login remains unavailable.

Verification: `cargo test -p e-server --test architecture` passed all 12 tests after reproducing the baseline cycle. `cargo test -p e-tui --lib -- math_graphics transcript_layout render:: ui::selection ui::transcript selection_tests shared_mcp retired_login syntax:: link_copy overlay disabled_images` passed all 99 selected tests. A wider main-pane run also found an unrelated `pending_submissions_render_before_any_agent_echo` failure expecting “Thinking”; it failed identically on clean `e327707`.
