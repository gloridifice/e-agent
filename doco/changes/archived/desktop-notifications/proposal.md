<!-- doco:lifecycle v=1 created-at=2026-12-20T11:33:17Z completed-at=2026-12-20T12:23:39Z archived-at=2026-12-21T07:26:30Z -->
# Desktop notification routing and toast queue

## Purpose
Desktop currently overwrites earlier errors in single slots and can report a failure in more than one place. The native client needs one way to decide where feedback belongs, regardless of whether the service or a local action reported it.

## Scope and acceptance
Keep both source adapters and all display policy inside e-desktop. Route by meaning, not origin. Show recognized input feedback in the owning composer, keep actionable local validation near its controls, and send other transient notices to a window-level bottom-right stack instead of the top banner. Keep durable outcomes, retry, delivery uncertainty and decisions in context. No protocol or headless changes, new reverse dependencies, persistent notification center, TUI or website changes.

Verify that a service rejection and a local input mistake preserve the correct draft, unknown transient notifications from either source reach the stack once, and background notifications identify their conversation without changing focus. New cards enter below older ones without moving content. Verify severity cues, independent expiry, manual dismissal, hover pause, bounded queuing and duplicate handling, including a narrow native window. Update the desktop architecture and presentation contract.

## Result
Desktop now routes service and local feedback by meaning. Input feedback stays with the draft, while other transient messages use a bounded, nonpersistent toast stack. Retained diagnostics, decisions and delivery state stay in context without a second transient report. No service or wire changes were needed. Hidden Windows keyboard and pointer acceptance verified the routing and stack. After integration, 19 scoped Rust tests passed, including coverage for clearing stale decision feedback after a later accepted submission.
