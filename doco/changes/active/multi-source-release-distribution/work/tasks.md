# Execution tasks

- [x] 1.1 Verify a public code mirror and real release attachments.
  Acceptance: Public master and tag match GitHub and all sample assets match anonymously.
- [x] 1.2 Automate non-destructive sync and repair.
  Dependencies: 1.1
  Acceptance: Published channels share the copy step; a rerun skips identical uploads.
- [x] 2.1 Implement homepage selection.
  Dependencies: 1.1
  Acceptance: Both origins and fallback are usable without arbitrary asset URLs.
- [x] 2.2 Implement signed discovery and transfer fallback.
  Dependencies: 1.1
  Acceptance: Version wins over latency, invalid downloads cannot install and another origin can recover.
- [ ] 3.1 Verify workflows, UI and desktop and synchronize current documents.
  Dependencies: 1.2, 2.1, 2.2
  Acceptance: Record live and scoped checks and outstanding platform limitations.

## Verification
1.1: Anonymous git ls-remote confirmed master 41683fca, v0.5.3 at 1335f92a and a separate mirror-info HEAD. Downloaded all 18 Gitee attachments anonymously and checked their SHA-256 against GitHub release digests. Both release redirect chains lack CORS headers; the Gitee catalog permits cross-origin reads.

1.2: Running the mirror script with `--tag v0.5.3` confirmed the existing tag and verified all 18 anonymous downloads without uploading. Truncated, oversized and incorrect bytes were rejected. `python -m unittest tools.distribution.test_preview -q` passed. Both workflow files parsed; a hosted run requires the dedicated mirror secret.

2.1: `npm run build` passed. Chromium on the production preview selected Gitee live. Intercepted requests verified GitHub outage on a narrow viewport, a newer GitHub release than the mirror, offline fallback and a failed GitHub latency probe. Manual selection changed both package and checksum links.

2.2: `cargo test --locked -p e-desktop -q -- releases:: update::` passed 17 scoped checks on Windows, with two opt-in cases ignored. Ran `public_mirror_serves_the_publishers_signed_client` separately with the published Stable public key. Both manifests and signatures matched; the verified transfer and staged archive digest passed. No installation was performed.

3.1: Current architecture, presentation, release and testing guides updated. Formatting and diff checks passed. Pending: hosted workflow with the dedicated environment credential, forced interruption during an actual transfer, Linux native execution and Preview release exercise. No tag or product release created on GitHub.
