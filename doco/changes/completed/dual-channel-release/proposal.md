<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-28T07:48:55Z archived-at=- -->
# Publish Stable and Preview independently

## Purpose

Ship a Preview of a formal release commit without making Stable depend on Preview. Keep the manual path for features that have not reached Stable.

## Scope and acceptance

- A protected `vX.Y.Z` push matching the effective workspace version can independently start both channels. A manual dispatch can publish Preview alone, only from protected `master`. Other sources cannot publish or sign Preview.
- Automatic Preview publishes only for the first published Preview or a strict descendant of the current Preview's actual tag commit. Same, older and diverged commits are skipped with a reason. Both sources must also match or advance the version in the current published Preview's signed Windows manifest. Automatic downgrades skip with a reason; manual downgrades fail. Unverifiable baseline data stops either source. Manual dispatch is not subject to the ancestry restriction.
- Both Preview sources share one publisher queue, monotonically numbered tags, separate signing environments and the existing prerelease, assets and Windows update channel. An old rerun cannot overwrite or supersede a newer numbered Preview. Stable Latest, package managers, local packages and macOS update behavior are unchanged.
- Verify workflow routing and distribution behavior offline. Document repository protection and rollout steps needed before activation; do not change or run anything on GitHub.

## Result

Implemented and verified locally. Manual dispatch is restricted to protected `master`; the protected stable tag trigger remains independent. Both Preview sources enforce the signed workspace-version floor at allocation and publication. Repository rollout is pending; no hosted workflow or publication was run.
