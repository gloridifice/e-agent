# Implementation

## Baseline and goals

At 9bb65d6d, warm callers inherit the publisher's mirror permissions, and release branches build update-disabled packages.

## Overall approach

Split the read-only build graph from release.yml. Warm only compiler inputs in independent jobs; save usable caches on failure. Run qualification and all native packaging checks before sealing a candidate, including the previous Windows Setup upgrade.

## APIs and data model

Use a distinct candidate mode with Stable client identity and baseline, never signing authority. Bind an attempt-specific receipt to immutable GitHub artifact IDs and archive digests, the repository, SHA, version, signing configuration and latest baseline.

## Algorithms and rules

Local preflight checks eligibility. Recheck on the protected tag, verify archives before extraction in a read-only job and pass only validated files to existing signing and publishing jobs. Fail closed rather than rebuilding.

## Fixed decisions and discretion

Developer ID requires a separate protected macOS helper signing and pinned-client build; never promote ad hoc files in that mode. Preview retains its independent build and permissions.

## Verification and documentation impact

Verify locally with actionlint, release unit tests, read-only GitHub artifact retrieval and Doco checks. Hosted cache saves, protected signing and publication require authorized CI runs. Update architecture and release guides.
