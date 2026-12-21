<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=2026-12-13T11:01:41Z archived-at=2026-12-21T07:24:59Z -->
# Make Bridge source and mirror checkouts byte-stable

## Purpose
Mixed CRLF and LF checkout behavior causes false stale-asset failures even when Git blobs match.

## Scope and acceptance
- Apply a scoped Git text policy for mirrored Bridge sources and outputs. Preserve byte-for-byte verification, binary assets and package semantics. Do not deploy or edit a user profile.
- Verify a fresh checkout with core.autocrlf=true, release asset and protocol checks and the Bridge tests. No protocol or runtime changes.

## Result
Git now checks out only the mirrored Bridge manifests and JavaScript modules with LF on both sides. The byte comparison, package contents and protocol are unchanged.

Verification: A temporary `git -c core.autocrlf=true checkout-index --all --prefix=…` export from the staged index produced 27 byte-identical LF pairs while an unrelated test retained CRLF. Both `sync-release-assets.mjs --check` and `sync-protocol-contract.mjs --check` passed, as did all 113 Bridge tests with a temporary home. The asset check rejected a single CRLF introduced in the exported mirror.
