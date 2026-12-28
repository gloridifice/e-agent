<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-28T04:40:52Z completed-at=- archived-at=- -->
# Local Desktop package timestamp

## Purpose
Distinguish locally packaged Desktop builds made from the same product version without changing that version or its update behavior.

## Scope and acceptance
- Capture the packaging machine's local time once for each optimized local Preview or Release package. Use `YY.MMDD.HHMM` in the custom title bar and Settings → Updates → Current build, labeled Preview or Stable. Keep the title-bar label muted and leave menu, drag and window controls usable.
- Append the same value to the existing Desktop filename label for Windows Setup and portable ZIPs and Apple Silicon DMGs. Leave install registration, version comparison, channels, tags, and CLI archives unchanged. Omit the timestamp from Debug, direct Cargo builds, published builds, and rehearsals.
- Verify both local variants, the filename and build identity boundary, and the excluded build modes. Exercise the Windows UI with isolated hidden fixtures and report any native platform limits.

## Verification
Windows x64 packaging with reused speech helpers produced Setup and portable ZIPs for both variants in an isolated target. Each filename matched the bundled client's build info and the timestamp shown in the title bar and Current build. Setup product versions remained `0.5.0-preview` and `0.5.0`. Hidden mock sessions verified menu and Settings navigation and the title bar at a 560-logical-pixel window width without showing or focusing either window. No installer was run.

All 11 distribution tests passed, covering artifact naming, unstamped CLI archives, and the excluded package modes. Scoped Rust guard checks passed for a same-target unstamped rebuild and for Debug, published, and rehearsal identities with stale timestamp input. The separate full direct Desktop rebuild timed out. macOS naming was tested without building or mounting a DMG or opening a native macOS window.

## Result
Implemented and verified on Windows. The change remains active; no completion or archive operation was performed.
