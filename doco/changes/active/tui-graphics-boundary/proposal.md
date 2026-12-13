<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=- archived-at=- -->
# Remove the TUI graphics dependency cycle

## Purpose
A file-link gesture calls back into ui, closing a large cycle through app. The architecture gate fails even on the baseline.

## Scope and acceptance
- Move low-level graphics suppression to a neutral owner and remove remaining real back edges as needed. Preserve link interaction, overlays, clipping, public call behavior and graphics opt-in.
- Pass the unmodified e-server architecture test and relevant e-tui rendering or link checks. Do not add scanner exclusions, relax the graph or redesign the UI.

## Result
Pending — not completed.
