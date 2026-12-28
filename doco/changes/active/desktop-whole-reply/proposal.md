<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-28T14:45:47Z completed-at=- archived-at=- -->
# desktop-whole-reply

## Purpose
Selecting the entire reply is awkward across paragraphs and separate code views. Let Desktop users quote a finalized answer directly.

## Scope and acceptance
Place Quote between Copy and the timestamp in ordinary and Workspace Bot chats. Reuse the selection glyph, copy control styling and inline reference workflow. Insert original Markdown at the caret, preserve the draft, focus the editor and never send on click. Reject oversized or incomplete sources without partial insertion. Keep protocol limits, selection quoting, copying and other surfaces unchanged. Verify both chat types, excerpts, focus and limits in hidden Desktop fixtures. Update presentation and interaction contracts.

## Result
Implemented the shared footer action and whole-reply navigation. The existing reference format and limits are unchanged.

Verification: `cargo build --locked -p e-desktop --bin e-desktop` passed. Windows hidden fixtures at 1400 × 1300, 2× scale, confirmed insertion inside a draft, immediate typing without refocusing, no send, complete Markdown previews, source highlighting across prose and code, and subsequent selection quoting in both ordinary and Bot chats. Copy and paste preserved Markdown. An 8,000-byte reply fit; 8,001 bytes, excess aggregate metadata and a seventeenth reference produced errors without partial insertion.
