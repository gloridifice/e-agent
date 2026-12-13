<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=- archived-at=- -->
# Hide unsupported application retry in shared sessions

## Purpose
The Behavior switch promises five retries even though shared Pi starts with application recovery disabled.

## Scope and acceptance
- Do not present a mutable retry switch or enabled-recovery tip in the shared frontend. Preserve the stored setting and any supported non-shared consumer. Native retries remain untouched.
- Keep settings cursor, rendering and editing aligned after filtering. Check the real settings path and relevant tests. Reconcile configuration documentation with the shared IPC availability contract.
- No new scheduling or retry IPC: enabling extra model calls is not part of this fix.

## Result
Pending — not completed.
