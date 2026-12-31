<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T03:50:14Z completed-at=2026-12-31T04:15:29Z archived-at=- -->
# interface-locales

## Purpose
Desktop and TUI only offer English and Simplified Chinese. Issue #33 adds five interface locales without changing application or agent protocol.

## Scope and acceptance
Offer French, Japanese, German, Spanish and Korean in both clients' language pickers. Retain the existing stored locale codes and defaults. Ship offline catalogs for frontend-owned strings, including settings, help, approval controls and error explanations. Preserve provider output, commands and user content. Verify locale persistence and rendering, catalog coverage and interpolation, and synchronize the configuration and interaction contracts.

## Result
Desktop and TUI ship all five locales and retain existing language preferences.

## Verification

Windows hidden Desktop confirmed that all seven choices fit at 1120 × 780 (125% DPI) and that clicking Japanese from French updates and saves the selection. The real TUI rendered its settings page in all five new locales with disposable local services. Scoped Desktop and TUI tests passed for persistence, approval copy, initial setup, configuration and catalog coverage. Formatting, workspace Clippy and catalog interpolation checks passed. Other platforms and comprehensive native-speaker copy review were not exercised.
