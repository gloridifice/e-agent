# Implementation design

## 1. Baseline and goals
At 266541ea, assignment::finish writes the terminal outcome and sends a task through the registry. The coordinator holds at most 32 offers in memory, filters on arrival and clears them on controller change. Ordinary input alone should defer rather than discard. Concurrent prompt schema and child-assignment work is outside this tree.

## 2. Overall approach
Keep eligibility in the owner actor, persistence in e-agent-store and native input correlation in LiveTranscript. Signal work with a coalescing per-session notification; query the ledger only on demand. No model polling or client control changes.

## 3. APIs and data model
Add a writer-created SQLite extension keyed by task, with a fresh live delivery scope, phase and optional unique native input delivery operation. Keep the terminal summary in bot_tasks, not in the outbox. Existing databases gain an empty table; older readers ignore it. Reserve the scope for launches and continuations. Only the winning transition makes an armed row pending. Select one pending result by owner and scope, fence it with the native delivery and commit its receipt in the matching admission transaction.

## 4. Algorithms and rules
Keep an eligibility hint through ordinary work, controller gaps and user pause. Invalidate grants on controller changes independently of delivery. Recheck the live controller before handoff; only proven pre-submit withdrawal can release the fence. A rejected or ambiguous native attempt is never offered again. Retire outstanding scope on Stop All, binding loss or exclusive startup. Scope rotation fences late completions. No autonomous activation or replay. Use indexed reads and one-flight dispatch.

## 5. Fixed decisions and discretion
No global schema version collision with parallel work, no reconstruction from delivered=false and no changes to ordinary delegation. Names and helper placement are local choices.

## Approved extension
Use the same outbox for live uncertainty warnings, not startup reconciliation. Save a bounded per-task checkpoint before promoting a waiting dispatch; expose it on exact owner status and failed or uncertain notifications without changing the catalog or overwriting the final outcome. Capture branch and local correlation at the shared dispatch boundary, keeping disk policy and bounded logging in the service. Never persist raw errors or protocol data in diagnostics.

## 6. Verification and documentation impact
Demonstrate loss on the old service under controller churn. Exercise ordinary input, multiple notifications, pause and retirement, crash safety, correlated receipts and migration with isolated service and store tests. Update current architecture, runtime and storage contracts; no ADR change.
