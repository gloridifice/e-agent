<!-- doco:lifecycle v=1 created-at=2026-12-18T04:45:05Z completed-at=2026-12-21T07:24:54Z archived-at=2026-12-21T07:28:10Z -->
# permission-levels

## Purpose
Replace the launch-time boolean with live, scoped control over native operation approvals and access to saved tool fields.

## Scope and acceptance
Default to full access, migrate explicit booleans to automatic/manual, fail closed on invalid settings. Both clients change the shared default and independently override or inherit per conversation. Reevaluate outstanding parent and ordinary child actions without cancelling work. Prefer native full modes where available; never answer questions, authentication or trust, change OS policy or relax constrained runs. For ACP, trust a valid current one-time tool request in Full access even if prior operation arguments differ. Reject contradictory evidence in Automatic and Manual. Keep request ownership and lifetime checks at every level. Full access also releases a requested historical tool argument or result without prompting, including a valid pending review when the level changes. Automatic and Manual still require controller review. Preserve the one-time scope and paging constraints. Document native limits; popup styling is out of scope.

## Result
Delivered global and per-conversation permission levels, live controller-owned reviews for parent and delegated work, and one-time ACP decisions fenced to the native request. The effective level also governs access to saved tool fields. Independent Windows acceptance passed the integrated Desktop/TUI workflows and nine runs of the 72-case ACP matrix on `ee23560`. Follow-up IPC checks qualified the protocol revision, and independent review accepted the pending-review fix after a two-page Pi loopback run. Hosted providers and non-Windows workflows were not verified.
