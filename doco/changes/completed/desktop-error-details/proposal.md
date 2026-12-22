<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T07:19:33Z completed-at=2026-12-22T07:42:53Z archived-at=- -->
# desktop-error-details

## Purpose
Long errors can fill the desktop conversation, especially when an upstream response contains an HTML page instead of a diagnostic.

## Scope and acceptance
- Standalone Desktop transcript errors use tighter line spacing. Plain errors that exceed three display lines show only the first three by default; shorter errors have no disclosure control. The threshold follows the available width.
- When the error contains an HTML document, show a localized summary with an HTTP status when identifiable without reading the HTML body. Keep the original diagnostic available through an inline disclosure and whole-error copy. Render the original as literal text.
- Keep different errors separate. Leave retries, transient notifications, ordinary messages, history storage, mobile, and the terminal unchanged.
- The native mock and browser replica expose a named bilingual sample with short, wrapping, and HTML errors. Verify the default view, expand and collapse controls, width-dependent folding, and full-source copy in the samples.

## Result
Delivered the compact Desktop error rows and both demo variants. Ordinary notices, retry and delivery status, and history storage are unchanged.

Verification: Windows hidden `--mock` at 1500 × 1000 and 1000 × 850 showed separate errors, width-aware folding, literal expanded HTML, and copy from a collapsed error into the private draft. Chrome verified folding at two widths, both locales, and exact HTML copy by pasting into the demo draft. The Desktop build, the website production build, 17 conversation projection tests, and the scoped Desktop HTML-summary and isolated service tests passed. No live provider request was needed.
