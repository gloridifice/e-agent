# Implementation design

## Baseline and goals

At 49837b18 `Reveal::reply` excludes bodies over 8192 bytes. Nested tables use frame-local keyed state independently. GPUI retries unready measurements but uses their sizes for scroll math immediately. The list also discards initial uniform hints on first layout. `content::transcript` skips Bot activity after grouping. The isolated checkout contains no concurrent feature work.

## Overall approach

Preserve the existing list, native renderer and asynchronous parsing. Separate row visibility, state reuse and wheel handling rather than filtering the final scrollbar output.

## APIs and data model

Keep Markdown state in the visible chat's existing reuse window. Bound source bytes and entry count, check owner and displayed text, and let oversized views use continuous frame state only. Let the shared Markdown table renderer ask its host for reuse without giving it Desktop-specific policy. Avoid strong cycles through the parser's host.

## Algorithms and rules

Use the Desktop virtual list boundary to distinguish temporary layout from usable geometry. Keep wheel distance relative to a stable visible row until asynchronous measurement permits crossing; do not infer a position from a collapsed reply. Use current layout dimensions on reflow, preserve source anchors when rows move and cancel pending navigation on explicit jumps. Keep the normal tail and list virtualization. Filter Bot-only omissions in the row plan, before list sizing, including late Bot identity. Preserve original item indices and scope changes to presentation.

## Fixed decisions and discretion

Use application-side state only. Cache limits and local helpers can be tuned against the failing cases. Do not change external libraries or force parsing on the UI thread.

## Verification and documentation impact

Use the existing Desktop GPUI test driver with immediate draws before background work, plus isolated hidden Windows fixtures. Check ordinary grouping, paging, gallery and history siblings. No new protocol, persistent format, architecture or current contract. Related Bot presentation is tracked separately in doco:workspace-bot-desktop.
