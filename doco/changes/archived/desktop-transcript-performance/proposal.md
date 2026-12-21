<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-21T07:24:53Z archived-at=2026-12-21T07:27:14Z -->
# desktop-transcript-performance

## Purpose

Desktop scrolling rebuilds offscreen history. Automatic Preview also loads captured Read results before the user requests them.

## Scope and acceptance

Bound transcript rendering by the viewport, retain variable heights, scrolling, grouping, streaming, attachments and the inline composer. Target under 16.7 ms P95 to root paint for 2,000 fixture items. Restore historical Read previews as plain full paths without snapshot IO or highlighting until explicit selection. Keep live tools and other previews unchanged. No storage, wire or renderer changes. Report remaining presentation or device limitations.

## Result

Long conversations now use measured viewport rows. Pure stream extensions avoid full transcript delivery, repeated Markdown and highlighting work is bounded, and the working spinner uses scene animation. Historical Reads show plain paths until selected. Scoped tests and desktop fixtures passed, including the 2,000-item UI timing target. Display pacing on RTX 3070 remains unverified.
