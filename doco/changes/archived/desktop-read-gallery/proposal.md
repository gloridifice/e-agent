<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T06:57:31Z completed-at=2026-12-21T08:11:06Z archived-at=2026-12-21T08:11:14Z -->
# desktop-read-gallery

## Purpose
The desktop transcript shows file activity but gives no visual confirmation of the image an agent just read. Show a temporary inline gallery without changing side Preview or persisting pixels.

## Scope and acceptance
Use explicit local Read/View references and successful live completions through the shared session. Never infer filenames from text or commands or load on restore. Keep tool actions. Group consecutive image reads until another message or tool, preserving aspect ratios in a responsive masonry layout (480 px single maximum, 220 px target columns, 6 px gaps and radii). Use theme outlines, no duplicate captions, hover image copy with feedback and the existing zoom viewer.

Decode PNG, JPEG, first-frame GIF, WebP and BMP asynchronously with bounded work, 20 MiB and 32 million pixels per file. Silently omit failures. Discard stale results and release images and layout beyond three transcript viewports from the tail without reloading on scrollback. Verify live event projection, limits, grouping, geometry and eviction with focused tests and workspace formatting. Update the desktop presentation contract; no new history format or model payload.

## Result
Delivered the live Read/View image gallery with bounded asynchronous decoding, grouped responsive layout, stale-result fencing and tail-based eviction. The gallery remains separate from durable transcript and Preview data.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- context_menu_ scrollback_requests_history paging_ gallery_ temporary_session_delete --test-threads=1` passed 14 tests; one unrelated native gallery case was ignored. The gallery cases cover live projection, reattachment, supported formats and GIF first frame, source and pixel limits, masonry geometry, stale decode and eviction. `cargo fmt --all --check` passed.
