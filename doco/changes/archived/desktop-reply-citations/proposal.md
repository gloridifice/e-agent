<!-- doco:lifecycle v=1 created-at=2026-12-21T05:04:12Z completed-at=2026-12-21T06:17:02Z archived-at=2026-12-21T07:26:47Z -->
# desktop-reply-citations

## Purpose
Desktop users need to ask about specific words in a reply without manually copying context or losing the distinction between the quoted passage and their request.

## Scope and acceptance
- After selection inside one assistant reply, offer a quiet icon-only quote action near the selection. Preserve normal copy; dismiss on scroll, outside click or Escape. Exclude tools, reasoning, Preview and mixed selections.
- Insert multiple removable inline references at the owning composer's caret. Preserve order, snapshots and user text through draft restoration, queued editing, send, and history reopen. Sent bubbles retain interactive references without removal controls.
- Hover for 500 ms to animate a preview with muted context and distinct selected text. Allow crossing into the preview. Click to reveal and highlight the exact source temporarily; retain a readable snapshot without a false jump when unavailable.
- Send bounded surrounding text and explicitly distinguished selected text as earlier assistant material, linked to inline markers, separate from user instructions. Do not expose private or hidden data.
- No cross-conversation quoting, separate comment editor, HTML demo controls in production, or new TUI/mobile authoring surface.

## Result
Delivered inline desktop reply references with immutable context, delayed previews, source highlighting, editable drafts and queues, and interactive sent and reopened bubbles. Native Windows hidden-session checks with an isolated Pi loopback verified two references through submission and replay, edited queue delivery and draft recovery. Focused tests, formatting and workspace Clippy passed (warnings remain).
