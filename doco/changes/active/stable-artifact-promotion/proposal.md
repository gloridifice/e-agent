<!-- doco:lifecycle v=1 created-at=2027-01-01T11:01:37Z completed-at=- archived-at=- -->
# stable-artifact-promotion

## Purpose
Prevent test failures from starving dependency caches. Validate the actual Stable packages before tagging rather than repeating the build after a tag has been created.

## Scope and acceptance
Warm compiler caches independently of qualification with read-only repository access. A successful release/X.Y.Z push must qualify and seal Stable-configured packages without production secrets. Check eligibility before tagging; promote only a complete, unchanged, unexpired set from that exact commit and repository. Reject stale baselines and mismatched update keys. Keep Preview independent and Developer ID signing restricted to protected sources. Do not move existing tags or weaken tests.

## Result
Pending — not completed.
