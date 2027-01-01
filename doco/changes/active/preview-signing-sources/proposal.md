<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2027-01-01T15:27:35Z completed-at=- archived-at=- -->
# preview-signing-sources

## Purpose
The Preview workflow lost access to its environment secret at the reusable workflow boundary. Its manual entry point also required protection on master even for repositories that permit direct pushes.

## Scope and acceptance
Allow manual Preview publication only from master, regardless of branch protection. Keep automatic Preview restricted to newly created protected Stable tags matching the workspace. Limit preview-signing to the master branch and Stable tag pattern. Pass only the named Preview signing secret to the reusable publisher and keep it out of build jobs. Do not change Stable publishing, key material or branch protections. Verify allowed and rejected sources, workflow wiring and environment policy; confirm with a signed Preview after authorized deployment.

## Result
Pending — not completed.
