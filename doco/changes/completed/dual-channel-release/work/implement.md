# Design

## Baseline and goals

Before this change, `preview.yml` dispatched only from dev/main and called the shared `release.yml`. The Python packager controls source qualification, numbering and draft verification. Windows already publishes independent update manifests; optional macOS Developer ID signing currently shares an environment with Stable. The package-manager workflow listens to `Release`, not `Publish Preview`.

## Overall approach

Put Preview admission and allocation before the shared build matrix. Admit a manual dispatch only on protected `master`, and admit automatic runs only on protected stable workspace tag creation. Both Preview sources use one queue in `preview.yml`; neither needs the Stable run.

## APIs and data model

Pass only the selected Preview tag into the existing reusable release graph. Source validation in Python also covers build, manifest signing, publish and macOS certificate import. Release identity, updater manifests and build flags stay the same.

## Algorithms and rules

Use the highest valid published Preview number as the baseline. Resolve the release's Git tag to a commit (including annotated tags); never compare the release's target hint or infer ancestry from a shallow clone. Compare the prior commit to checked-out HEAD using GitHub's commit comparison API. For both sources, download only the baseline's Windows Preview manifest and detached signature, verify them with the Preview public key, and compare plain workspace SemVer numerically before allocating and again before publishing. Operational or malformed responses fail closed.

Inspect release records and Git tags when allocating a number. Recheck ancestry and tag availability at publication to cover job-only reruns with cached outputs, then claim the tag by creating its Git ref at the built commit. The release must use that existing tag. Failed drafts and refs are kept; rerun from allocation when a number is no longer usable. In a Preview rerun, artifact uploads can replace earlier artifacts with the same name in that run, including both runtime qualification artifacts.

## Fixed decisions and discretion

Preserve the existing manifest signing environments, separate the optional Preview macOS signing environment, and leave Stable and local packaging behavior intact. Repository owners must configure ref and environment protections before using the new sources.

## Verification and documentation impact

Exercise the actual plan and draft paths with a fake GitHub boundary, check workflow syntax and routing, and update repository operations and release documentation. Hosted signing and publication are out of scope.
