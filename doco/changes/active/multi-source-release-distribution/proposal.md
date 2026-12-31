<!-- doco:lifecycle v=1 created-at=2026-12-31T06:25:45Z completed-at=- archived-at=- -->
# multi-source-release-distribution

## Purpose
GitHub-only downloads can fail or stall even when the homepage or Desktop is reachable. Provide an official Gitee mirror without adding a second publisher or signing environment.

## Scope and acceptance
Mirror public master and published Stable and Preview tags and attachments. Verify anonymous access and byte identity, allow repair without rebuilding, and isolate failures from GitHub publication. The homepage must retain a usable download path without GitHub, prefer a responsive available source and allow manual selection. Desktop must choose the newest valid release within its channel before racing downloads, retry another source on failure, and retain signature, baseline and package checks. Do not change operating system installation semantics, package managers or signing keys. No arbitrary mirror URLs, cross-source resume or automatic deletion.

## Result
Pending — not completed.
