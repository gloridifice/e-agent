<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-30T07:06:14Z completed-at=2026-12-30T07:25:03Z archived-at=- -->
# shell-path-discovery

## Purpose
GUI launches can miss a terminal's active CLI and its interpreter (#38). Recover the user's search directories without teaching adapters the layouts of individual version managers.

## Scope and acceptance
- Preserve explicit adapter policies. Resolve names and launch children with the same ordered absolute directories: inherited PATH, recovered shell PATH, then known locations. Do not promote fallback directories when spawning the service.
- Replace the ban on shell initialization with one bounded, shared asynchronous probe per native host process. Run away from the workspace, consume only PATH, and preserve inherited and built-in lookup on failure. Never mutate the host environment or retry an agent launch.
- Use the login shell on macOS/Linux and include persisted machine/user paths and PowerShell profile changes on Windows. No new configuration UI, dependency inference or nvm-specific parsing.
- Verify competing launchers, child interpreter resolution, shared probes and failure handling with isolated fixtures, a native Windows check and a Linux cross-check. Real macOS GUI validation requires a separate Mac.

## Result
Native hosts share profile discovery across model probes, installation scans and session launches.

## Verification
In isolated Windows IPC checks with Windows PowerShell and PowerShell 7, three concurrent scans used one probe, both Pi and Codex were found, and child lookup respected the same precedence. Failed and stalled probes fell back. Scoped runtime, IPC, model and architecture tests passed. Runtime and test code passed a Linux target check; a Git Bash login fixture resolved a shebang through Node. Native macOS and Linux launches were not exercised.
