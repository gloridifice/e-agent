<!-- doco:lifecycle v=1 created-at=2026-12-20T12:47:19Z completed-at=- archived-at=- -->
# Integrate the multi-client refactor into master

## Purpose
Bring the remote-only mobile visitor and extracted client, store and UI boundaries into the current ACP-based product without undoing the Windows, release and Desktop work on master. Both parents independently claimed local IPC 52 for different changes. Treating them as compatible would let a stale service accept requests it cannot interpret.

## Scope and acceptance
- Preserve the ancestry of both parents. Preserve application data, product version, native DSH ACP, notification attribution, LAN startup preferences, release artifacts and the isolated acceptance runner. Adopt the portable visitor, shared projection, offline store, local catalog service and shared native UI. Do not reintroduce a production Desktop dependency on server code.
- Use matching local IPC 53 for the combined contract; reject both 52 lineages in either direction before any application request. Do not change LAN negotiation or weaken unknown-delivery, permission, identity or resource boundaries.
- Check production dependency graphs individually, compile and exercise Windows workflows with deterministic peers, and check packaging and web consumers. Require independent review of the integrated candidate and fix regressions before advancing local master. Separate unavailable platform checks from verified results. Do not certify iOS devices or close the incoming architecture change on this basis.
- No hosted model calls, release publication, pushes, adapter feature expansion or unrelated rewrites. Adapter parity is a subsequent change from the accepted master.

## Result
Pending — not completed.
