<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T06:57:31Z completed-at=- archived-at=- -->
# desktop-read-gallery

## Purpose
The desktop transcript shows file activity but gives no visual confirmation of the image an agent just read. Show a temporary inline gallery without changing side Preview or persisting pixels.

## Scope and acceptance
Use explicit local Read/View references and successful live completions through the shared session. Never infer filenames from text or commands or load on restore. Keep tool actions. Group consecutive image reads until another message or tool, preserving aspect ratios in a responsive masonry layout (480 px single maximum, 220 px target columns, 6 px gaps and radii). Use theme outlines, no duplicate captions, hover image copy with feedback and the existing zoom viewer.

Decode PNG, JPEG, first-frame GIF, WebP and BMP asynchronously with bounded work, 20 MiB and 32 million pixels per file. Silently omit failures. Discard stale results and release images and layout beyond three transcript viewports from the tail without reloading on scrollback. Verify live event projection, limits, grouping, geometry and eviction with focused tests and workspace formatting. Update the desktop presentation contract; no new history format or model payload.

## Result
Pending — not completed.
