<!-- doco:lifecycle v=1 created-at=2026-12-26T15:25:53Z completed-at=- archived-at=- -->
# bot-result-delivery

## Purpose
An assignment can settle while its coordinator is busy or briefly without control. Losing a volatile notification leaves no evidence that it is safe to offer the result. A missing receipt alone must never authorize a retry.

## Scope and acceptance
Persist a binding-scoped offer with the terminal outcome. Drain once behind ordinary input on the same eligible live Bot after temporary control loss or pause. Preserve status, cancellation and admission semantics. Fence attempts before native handoff, retire old scopes at Stop All, binding replacement and restart, and never synthesize offers from old history. Verify isolated service delivery and durable recovery, and update the runtime and storage contracts. No automatic activation, reassignment, work replay, historical backfill or client protocol changes.

## Result
The isolated service reproduced notification loss during a controller gap. A scoped durable offer now survives temporary holds, and a matching native admission commits the receipt. Retirement and uncertain dispatch never authorize replay. The additive table leaves historical assignments alone and does not consume a shared schema version. Isolated Codex and Pi service fixtures, scoped storage and actor tests, formatting and lint checks passed. The specific cause of the original incident remains unproven.
