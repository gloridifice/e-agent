<!-- doco:lifecycle v=1 created-at=2026-12-22T06:48:18Z completed-at=- archived-at=- -->
# Runtime: crate boundaries

## Purpose
Server-private imports couple six native implementations to product orchestration.

## Scope and acceptance
Extract six production adapter crates, a common SDK and ACP implementation. Preserve the existing external application entry points and disable crates.io publication without disabling local or GitHub builds. Verify isolated package checks, all six production dependency edges, packaged binary entry points, offline installability and existing release automation for binary packages. No hosted inference, native policy expansion or user data reset.

## Result
Pending — not completed.
