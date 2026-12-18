<!-- doco:lifecycle v=1 created-at=2026-12-18T04:45:05Z completed-at=- archived-at=- -->
# permission-levels

## Purpose
Replace the launch-time boolean with live, scoped control over native operation approvals.

## Scope and acceptance
Default to full access, migrate explicit booleans to automatic/manual, fail closed on invalid settings. Both clients change the shared default and independently override or inherit per conversation. Reevaluate outstanding parent and ordinary child actions without cancelling work. Prefer native full modes where available; never answer questions, authentication or trust, change OS policy or relax constrained runs. For ACP, trust a valid current one-time tool request in Full access even if prior operation arguments differ. Reject contradictory evidence in Automatic and Manual. Keep request ownership and lifetime checks at every level. Document native limits; popup styling is out of scope.

## Result
Pending — not completed.
