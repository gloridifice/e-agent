# Implementation design

## 1. Baseline and goals
At 41683fca, release.yml publishes signed GitHub assets for both channels. website/src/releases.ts constructs fixed GitHub URLs and crates/e-desktop/src/update/source.rs reads signed pairs and streams a single archive. Preserve the publisher and installation transaction.

## 2. Overall approach
The Gitee-only default branch mirror-info directs contributors to the upstream project and explains how to clone master. Never sync over this branch. Copy only published refs and original files using Git, gh and gitee. Verify public downloads against GitHub digests. Publish SHA256SUMS last as readiness evidence. Use independent CI credentials, not signing keys. No forced pushes or destructive replacements.

## 3. APIs and data model
Use the public release APIs for live catalog data plus a same-origin snapshot for offline use. Generate links from recognized tags and filenames only. Keep selection local to the download dialog. In Rust separate host policy, channel discovery and verified transfer. No changes to signed metadata or stored settings.

## 4. Algorithms and rules
Compare valid IDs before selecting transport. Pair metadata and signature per origin. For a fixed signed package race bounded prefixes, then stream only the winner and retry from offset zero on failure. Never race local rehearsals. Browsers cannot distinguish opaque HTTP errors from successful downloads. Prefer the first validated catalog entry for a version, merge later pages without discarding earlier results, and keep explicit source controls. Dispatch mirror uploads on master independently of the publication run.

## 5. Fixed decisions and discretion
GitHub remains authoritative. Gitee availability depends on anonymous access and attachment limits. If the sample cannot be mirrored, stop the affected work for owner review. Probe thresholds and UI layout are local choices.

## 6. Verification and documentation impact
Check real v0.5.3 objects anonymously, rerun for idempotency, exercise alternate catalog availability, build the site and run scoped Desktop checks. Update architecture, presentation and release guidance. Do not publish a new product release for verification.
