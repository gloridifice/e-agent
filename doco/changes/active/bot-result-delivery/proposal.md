<!-- doco:lifecycle v=1 created-at=2026-12-26T15:25:53Z completed-at=- archived-at=- -->
# bot-result-delivery

## Purpose
An assignment can settle while its coordinator is busy or briefly without control. Losing a volatile notification leaves no evidence that it is safe to offer the result. A missing receipt alone must never authorize a retry.

## Scope and acceptance
Persist a binding-scoped offer with the terminal outcome. Drain once behind ordinary input on the same eligible live Bot after temporary control loss or pause. Preserve status, cancellation and admission semantics. Fence attempts before native handoff, retire old scopes at Stop All, binding replacement and restart, and never synthesize offers from old history. Verify isolated service delivery and durable recovery, and update the runtime and storage contracts. No automatic activation, reassignment, work replay, historical backfill or client protocol changes.

Also alert the original eligible coordinator when a live assignment becomes uncertain. Keep the latest successful dispatch of a merged assignment available as separate evidence, including after failure or restart. Distinguish native dispatch failure stages without recording content. Verify with an isolated service, including a real worker loss after promotion, cancellation and original-scope fencing.

## Result
A scoped durable offer survives temporary holds. Native input admission commits the receipt, including for an unknown-outcome warning, without changing the task outcome. Retirement and unconfirmed delivery never authorize replay. Merged follow-ups keep the last successful dispatch separately. The new tables leave historical assignments alone. Service-local diagnostics identify the first observed dispatch fault without collecting content. Isolated service tests verified worker loss, prior results after restart, explicit failure, cancellation and delivery fences. Shared dispatch, installed Pi loopback, storage, actor, architecture, formatting and lint checks passed. The original incident's specific cause remains unproven.
