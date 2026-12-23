<!-- doco:lifecycle v=1 created-at=2026-12-23T05:01:12Z completed-at=2026-12-23T05:51:46Z archived-at=- -->
# windows-local-update-rehearsal

## Purpose
Exercise a signed Windows Desktop update and its native controls on one workstation, without hosting a release or using production trust. This delivers an offline acceptance path related to, but not replacing, `doco:windows-desktop-updates`.

## Scope and acceptance
- Build two Windows x64 generations, generate a signed installed baseline and update feed with the publication format, and ship a copyable portable demo that starts at the older generation.
- Discover the newer generation beside Settings. Copy and verify on click; restart only on confirmation. After replacement the newer generation is visible and the prompt is gone.
- Reject untrusted, incompatible, downgraded or corrupt inputs without installing. Preserve the service and other work. Use an atomic Desktop-only replacement when all other managed files match; require manual upgrade when safe replacement cannot be proved.
- Configure ordinary published builds for their own remote channel; keep local selection out of Release and rehearsal signing trust out of published builds. No production publication, full-service maintenance, or complex session recovery.

## Result
Delivered a signed, resettable portable Windows rehearsal and shared Desktop-only update path. Hidden native acceptance on disposable copies verified cancellation, tamper rejection, replacement, automatic restart into the new version without a repeated offer, and unchanged sibling binaries. Release excludes local selection. Online publication and upgrades requiring companion or service replacement remain outside this acceptance.
