<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T14:35:51Z completed-at=2026-12-19T14:44:49Z archived-at=2026-12-21T07:27:41Z -->
# finder-tide

## Purpose
The macOS disk image leaves layout to Finder. Apply the approved Ferra tide preview to the native drag-to-install window.

## Scope and acceptance
Use the supplied graded wave frame, dotted arrow, rounded dark macOS app icon and two native Finder items. Keep app names, the Applications link, signatures, CLI and Windows branding intact. Build without Finder automation, include Retina artwork, and check layout and background references on a mounted local Preview alongside existing smoke checks. Document any new build prerequisites. No HTML controls, installer code or credential changes.

## Result
The macOS packager now builds the native Finder layout with the approved artwork and rounded icon.

## Verification
An Apple Silicon Preview repack passed the mounted layout, link, signing, voice pin and CLI smoke checks. macOS resolved the background alias after remounting and AppKit read both 688 × 404 and 1376 × 808 representations at the intended logical size. Actionlint passed. Finder was not opened on the user's desktop.
