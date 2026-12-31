<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T04:22:55Z completed-at=2026-12-31T04:33:07Z archived-at=- -->
# website-locales

## Purpose
The website and embedded replica support different language lists. Users who choose French or Japanese get English controls in the demo, and three newly supported app locales are unavailable on the site.

## Scope and acceptance
Offer the same seven locales on the public homepage, download dialog and embedded replica. Share discovery and labels, persist a selection from either picker, and preserve drafts, session identity and user content across changes. Keep the existing Chinese and English sample transcripts; standalone design labs are out of scope. Verify a static build and the public workflow in a browser.

## Result
The homepage and embedded replica share a seven-language preference. The product details, downloads, general settings, Bot controls, and activity labels follow it. Existing example transcripts remain bilingual.

## Verification

The production Vite build and TypeScript checks passed. Headless Chromium exercised browser-language detection, localized download dialogs, the seven-choice settings panel, switching from the replica, draft and active-tab preservation, and restoring the selection after reload. All five additions were checked, including a 390-pixel German viewport. Translation placeholders were verified against source text.
