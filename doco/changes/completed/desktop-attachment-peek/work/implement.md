# Implementation design

## 1. Baseline and goals
At clean 6d2df71, [files.rs](../../../../../crates/e-desktop/src/ui/files.rs) builds the shared card strip, handles draft/reference hover and implements attachment menus. `attachments.rs` resolves local files and clipboard bytes, with history gated by receipts. [images.rs](../../../../../crates/e-desktop/src/ui/images.rs) owns bounded image decoding, viewer and export. The earlier attachment change excluded text preview; this change adds it, keeping the existing authorization boundary.

## 2. Overall approach
Use a transient window-level controller on Desktop for the single pointer, not per-message or persistent state. Feed it measured card anchors and the actual Card, draft owner if any and identity of the rendered target. Do not trigger on inline references. Cancel pending dwell or dismissal on retarget. Drop invalid anchors and suppress interaction on exit. Share the existing selection scope machinery, context menu, image loader/budget, motion helpers and frame clock. Menu navigation suspends dismissal. Use the existing modal viewer for enlargement.

## 3. APIs and data model
Read only recognized UTF-8 text from a resolved File on a background worker. A chunk takes the next byte offset and returns text and continuation; never split a scalar, conflate a read error with more data or allow stale work to update a new target. Allow only one outstanding continuation, requested from user scroll, and reset scroll on switch. Preserve explicit whole-text copy as a separate user action. Report unavailable data locally. Pictures use bounded original decoding, not cropped card art.

## 4. Algorithms and rules
Place above the raised card when space permits, otherwise use the roomier side. Keep the side independent of content height. Clamp to viewport and fit within 480 × 360 for text or 480 × 400 for images at normal scale. Animate the near edge and extent independently so resizing never moves metadata vertically on the same row.

## 5. Fixed decisions and discretion
Respect the approved 500 ms dwell and grace; animation tuning and private helper names are local choices. No open design questions.

## 6. Verification and documentation impact
Check chunk boundaries and invalid content, run native Windows hidden interactions and inspect rendered frames, run formatting and Clippy. Update [presentation](../../../../specs/presentation.md) and [interaction](../../../../specs/interaction-and-sessions.md). No architecture boundary, ADR, dependency or stored format changes.
