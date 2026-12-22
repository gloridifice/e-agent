<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T02:28:58Z completed-at=- archived-at=- -->
# adapter-turn-settlement

## Purpose
A missing tool or a provider diagnostic can terminate an otherwise healthy binding. Missing cancellation replies and child events can also leave work waiting after the user stops it.

## Scope and acceptance
- Separate Claude tool requests from execution. Keep the existing inventory and approval boundary; accept correlated evidence of non-execution, handle quota notices and match cancellation outcomes.
- Classify Cursor failures without reporting success. Preserve uncertainty when evidence is missing. Do not admit a cancelled ACP prompt solely from its cancellation response.
- Bound stalled native control and retry waits, keep late Antigravity updates out of subsequent prompts, and ensure managed child delivery and shutdown do not lose output or hang.
- Exercise scoped protocol and service regressions, with isolated native CLI checks where available. No automatic replay, permission expansion, native account changes or new provider dependencies.

## Result
Pending — not completed.
