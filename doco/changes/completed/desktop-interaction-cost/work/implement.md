# Implementation design

## Baseline and goals

Clean 3f1f8e9, pinned GPUI. The existing virtual transcript and delayed Preview are already delivered by doco:desktop-transcript-performance. This is not the ETW and Tracy harness in doco:desktop-performance-baseline. Keep all runtime changes in the Windows desktop frontend. No dependencies, new worker, public API, persistence or vendored edits.

## Overall approach

`interaction_perf.rs` dispatches input through TestApp updates. GPUI flushes dirty windows in test mode before the explicit `Window::draw`. Count application renders through an uncached test-only parent, split elapsed time at the end of dispatch/update, and report total, automatic and forced intervals plus render counts. Retain the fixture, checks, warmup, combined timing and page order. Identify each switch destination. Use the calibrated test on unchanged product code as the baseline; keep both binaries outside source control. Compare at least three alternating pairs with nearest-rank P50/P95 and ranges. Do not infer displayed frames from CPU work.

## APIs and data model

The benchmark owns its counters and finite sample vectors. The UI thread owns element-local metrics and ListState, not the session projection. Deferred rows resolve fields through the current Desktop entity. Missing owners render empty; no callbacks retain the window.

## Algorithms and rules

1. Keep `content::rows`, grouping, token identity, Preview and `SlidingHighlights` as owners. Reuse natural text metrics for restored, settled grouped file targets at the window/row boundary; key by displayed text and actual typography/scale. Bound retention to rendered elements. Supply known geometry rather than repeating intrinsic flex measurement. Keep native text, padding, marker, separator, tooltip and event targets. Retain the normal path for live, ambiguous or oversized content. No reuse of a previous hitbox or stale colors.
2. In [the shortcut editor](../../../../../crates/e-desktop/src/ui/menus/settings/shortcuts.rs), derive ordered matching fields and scope breaks from the current draft. Use a top-aligned GPUI variable-height list, retaining scroll for unchanged results. Rebuild measurement state for changed filters or layout inputs; never use filtered offsets as action identities. Render through a weak Desktop handle only during list layout, with the original field index as namespace. Keep fixed header, footer, capture, empty state and popup. No strong cycle or edit via stale field.
3. Restrict backdrop reuse to stable transcript work while Settings is open. Prefer GPUI scene reuse for an eligible idle list with a stable boundary; bypass for dynamic content and invalidate for incoming changes, style or geometry changes and dismissal. If replay cannot safely follow GPUI invalidation, reuse only measured static content and isolate its layout instead. Never hold arena elements across frames, suppress live events, freeze the entire workspace or skip visible rows. Use existing GPUI primitives and preserve highlight measurement.

## Fixed decisions and discretion

Preserving all interactive targets and bounding reuse to the view are mandatory. Cache keys and local helper shapes are discretionary; correctness takes priority over the breadth of reuse.

## Verification and documentation impact

Check live and restored content, Preview ownership and geometry, narrow and wide shortcut search, scrolling and capture, and switching Settings with changing appearance. Use isolated hidden fixtures and independent QA, no real credentials or visible automation. Run scoped Rust tests, formatting and Clippy. Update the performance guide only; architecture, interaction and presentation contracts and ADRs remain unchanged.
