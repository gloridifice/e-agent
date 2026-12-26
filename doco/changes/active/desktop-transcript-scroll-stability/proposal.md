<!-- doco:lifecycle v=1 created-at=2026-12-26T14:58:41Z completed-at=- archived-at=- -->
# desktop-transcript-scroll-stability

## Purpose
Scrolling back into a long Desktop reply can empty the viewport for a frame, change the proportional scrollbar dramatically or skip most of the reply. The problem affects both ordinary and Bot chats.

## Scope and acceptance
Keep the visible neighbor, scroll range and pixel motion stable when crossing an already measured reply repeatedly. Preserve wheel input during first asynchronous layout, including nested tables. Bound retained Markdown by source bytes and count. Omit hidden Bot activity from the layout plan without changing source identities or ordinary folding. Check reflow, history insertion, new output and return to tail. Restore the existing Desktop presentation contract; no renderer fork, dependency change, persistence change or scrollbar animation.

## Result
Pending — not completed.
