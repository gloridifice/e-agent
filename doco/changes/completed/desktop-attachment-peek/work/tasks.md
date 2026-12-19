# Execution tasks

- [x] 1.1 Implement bounded attachment text reads and reuse image decode/export.
  - Acceptance: UTF-8 and binary boundaries are safe, clipboard and local files work, no eager full-file preview read.
- [x] 1.2 Connect the shared hover surface, selection, motion and contextual actions.
  - Dependencies: 1.1
  - Acceptance: [Design](implement.md) interactions work for draft and sent cards, including near-edge metadata, switching and menu lifetime.
- [x] 2.1 Verify native interactions and synchronize current contracts.
  - Dependencies: 1.2
  - Acceptance: Inspect hidden frames, run scoped tests, formatting, Clippy and Doco checks; review presentation and interaction specs.

## Verification
- `cargo build --locked -p e-desktop --bin e-desktop` passed. `cargo test --locked -p e-desktop --bin e-desktop -- attachments::tests shortcuts::tests::images:: shortcuts::tests::context_menu` passed all seven, including local and memory-backed split UTF-8 reads and invalid tails.
- Windows hidden fixture, 2400 × 1600 at 2×, with a receipt-backed five-card user message. Inspected early dwell, grace and exit frames, portrait and panoramic pictures, short and long text, instant retarget and reduced motion. Scrolled past line 219, switched away and back to line 1. Drag-selected text, copied and pasted it into the composer. Opened the viewer and dismissed with Escape.
- Used the panel menu to copy a picture, pasted it into a draft and added a long paste. Verified fixed metadata above and below, continued scrolling, menu retention, draft removal and no sent mutation actions. Confirmed hidden status matched the launched PID. Native save dialog and macOS not exercised.
- `cargo fmt --all --check`, `git diff --check` and `cargo clippy --locked --workspace --all-targets` passed; warnings outside Desktop. Updated both current contracts and checked the Doco package.
