<!-- doco:lifecycle v=1 created-at=2026-12-18T03:11:38Z completed-at=2026-12-21T07:24:52Z archived-at=2026-12-21T07:26:18Z -->
# desktop-message-layout

## Purpose
Desktop folds by Preview eligibility and a list of specific closing events. Independent row margins and a footer correction make temporary activity hard to align. Give the desktop one layout policy and extensible message indicators.

## Scope and acceptance
Group work and temporary progress, closing on every non-activity message. Compact counts both thinking and calls and retains only the latest work at the open tail. Keep Standard's three edge rows on each side. Preserve source identity, Preview, manual expansion and scroll anchors. Merge neighboring margins by maximum (16 px for activity and standalone emphasis, 22 px for replies and bubbles). Share a frame clock across per-instance indicators. Verify both list paths and update the desktop presentation contract. No service, history format, terminal or website changes.

## Result
Delivered a shared transcript layout for ordinary and virtual lists, consistent mixed-work folding and frame-clock-driven message indicators. All 49 scoped tests passed on master. Independent hidden Windows re-review confirmed that switching display modes preserves the progress anchor, reduced-motion indicators stay static and each reply copies its own Markdown. Live retry backoff cadence was not measured.
