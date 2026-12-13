<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=- archived-at=- -->
# Make Bridge source and mirror checkouts byte-stable

## Purpose
Mixed CRLF and LF checkout behavior causes false stale-asset failures even when Git blobs match.

## Scope and acceptance
- Apply a scoped Git text policy for mirrored Bridge sources and outputs. Preserve byte-for-byte verification, binary assets and package semantics. Do not deploy or edit a user profile.
- Verify a fresh checkout with core.autocrlf=true, release asset and protocol checks and the Bridge tests. No protocol or runtime changes.

## Result
Pending — not completed.
