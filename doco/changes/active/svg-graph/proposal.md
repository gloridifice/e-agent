<!-- doco:lifecycle v=1 created-at=2026-12-30T08:27:14Z completed-at=- archived-at=- -->
# Theme-aware SVG graphs

## Purpose
Allow an assistant to explain custom diagrams and multi-series data in the conversation without generating a file, executing code or guessing the reader's theme.

## Scope and acceptance
Provide a read-only `e_svg` authoring guide and the live controller's semantic colors. Keep simple `echart` guidance. Render only complete `svg graph` blocks in native Markdown, using each viewer's theme and preserving literal fallback colors in copied SVG. Offer zoom, source toggle and body copy. Regular SVG, unsafe, unsupported, partial and oversized input and terminal output stay code. Do not execute SVG, load external resources, add a validation tool or change stored messages. Update the private session transport and document the matched-version requirement. Verify with scoped tests and an interactive native demo.

## Result
Pending — not completed.
