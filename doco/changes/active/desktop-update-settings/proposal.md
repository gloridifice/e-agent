<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-28T03:56:39Z completed-at=- archived-at=- -->
# Desktop update settings

## Purpose
Desktop users need to know which installation they are running, how to update it, and whether updates are available without waiting for periodic discovery.

## Scope and acceptance
Add a bilingual Updates page in native Settings with build identity, evidence-based installation source, update guidance and an explicit check. Share signed Windows discovery, preparation, retry and restart confirmation with the title bar; never download on discovery or restart without confirmation. Other installations may check release metadata but must not self-replace. Do not infer a Desktop installation from separate CLI packages. Keep fixtures offline and source detection independent of UI. No new workspace dependency edges or service changes. Verify scoped Rust checks, the dependency graph and the hidden Settings flow; report unavailable platform checks.

## Verification
The scoped Desktop tests passed, including the real sibling service rollback probe. Windows hidden sessions exercised Chinese and English settings, compact navigation, offline fixtures and a signed full-bundle rehearsal. The restarted build reported the new tag and its client and server files matched the target manifest. Both stable release manifests were readable without the GitHub API. Windows and macOS production graph checks passed for default and Preview builds. Native macOS Cask detection and live Preview discovery were not verified.

## Result
Pending — not completed.
