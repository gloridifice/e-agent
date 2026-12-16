# Implementation design

## 1. Baseline and goals
The shared actor checks OfferResult before dispatch. Ordinary Interrupt does not affect pending_results. Pi sends a single receipt-bearing custom message; native deliveries own one operation. Desktop clears awaiting_model on deltas; the Pi adapter drops block ends.

## 2. Overall approach
The actor serializes a live binding's callback pause, cleared on ordinary admission, explicit controller resume or retirement. Keep pending evidence independent of scheduling eligibility. Only live jobs and in-flight receipts continue holding shutdown during pause. StopAll retains its stronger semantics. Expose a snapshot and sequenced changes. Dispatch remains gated by the existing queue and native fences.

## 3. APIs and data model
Extend shared session IPC and bump its version. Keep the existing ledger schema and recovery rules: a retired binding cannot resume. Reserve ordered consecutive compatible command results for the same parent run in a single transaction with strict size and count limits. The lead task identifies one envelope and one receipt; confirm all its members together. Keep child permissions separate. Preserve inspection as read-only.

## 4. Algorithms and rules
User intent is recognized at the validated client action, not inferred from idle, tool errors, route changes or automatic interruption. Unconfirmed delivery is never offered again. Restore Desktop response wait on a semantic block boundary, not a timer or Markdown heuristic; preparation, execution, retry and settlement suppress it. No transcript content is added.

## 5. Fixed decisions and discretion
Task execution and callback delivery remain separate. Do not mutate user queues, external native packages or the history of earlier bindings. Local helper names and test fixtures are discretionary.

## 6. Verification and documentation impact
Exercise the Pi and Codex process fixtures, companion and focused Desktop tests. Update shared session, interaction, presentation and storage contracts as needed.
