# Execution tasks

- [x] 1.1 Implement bounded reply snapshots and shared prompt round trips.
  - Design: [implementation](implement.md)
  - Acceptance: Multiple references keep their positions, selected text and context. Ordinary inputs remain unchanged and the provider sees no private locators.
- [x] 1.2 Implement desktop selection, insertion, preview and navigation.
  - Dependencies: 1.1
  - Acceptance: Icon-only selection action, delayed animated previews, removal, accurate reveal and safe fallback work without disrupting copy.
- [x] 1.3 Preserve references through drafts, queued edits, sent bubbles and reopened history.
  - Dependencies: 1.1, 1.2
  - Acceptance: References remain interactive, ordered and conversation-local; only editable chips offer deletion.
- [x] 2.1 Verify the native workflow and synchronize current contracts.
  - Dependencies: 1.3
  - Acceptance: Exercise real pointer and keyboard flows, inspect preview and sent bubble, verify payload and restoration, run focused regressions, formatting, applicable Clippy and Doco checks.

## Verification
- `cargo fmt --all --check` and `cargo clippy --locked --workspace --all-targets` succeeded; Clippy reported warnings. Built e-desktop (acceptance) and e-server together.
- Scoped `cargo test --locked` for runtime reply_citations, client conversation projection, server history context and LAN timeline projection: 22 passed. `cargo test --locked -p e-desktop --bin e-desktop drafts::tests`: 2 passed.
- Windows hidden 1500×1000 desktop, isolated Pi with offline loopback: selected two bold phrases in one reply by dragging, clicked each quote icon, compared hover at 275 and 815 ms, submitted and inspected numbered excerpts at the provider. Closed and reopened the tab, inspected both chips and the preview in the sent bubble, then clicked to highlight the exact source. Also exercised keyboard insertion. Verified Ctrl+Enter queue editing while a request was held, delivery of the edited reference after release, and a separate unsent reference after closing and reopening. No external model or live LAN session used.
- Updated current architecture, presentation, interaction and storage contracts. Kept the existing AssistantMessage event with optional committed sequence so current consumers still recognize final replies.
