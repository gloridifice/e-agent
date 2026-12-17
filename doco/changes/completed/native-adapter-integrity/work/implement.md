# Implementation design

## 1. Baseline and goals
At 34384af7 the shared actor relies on backend-specific evidence in e-server/src/backends. The clean worktree starts from this version. ACP can silently cancel callbacks, and frontend outcome strings differ from the durable reducer.

## 2. Overall approach
Keep native parsing and decision lifetimes inside the owning adapter. Reuse shared tool observations, interaction events and submission correlation. Keep frontend messages localized and raw outcomes intact.

## 3. APIs and data model
Use private per-prompt and per-message state to retire decisions and account for output. Use existing typed events to report sanitized refusals without rejecting the submission. No wire or database migration.

## 4. Algorithms and rules
Match terminal tool identity before forwarding decisions; decline ambiguous context. Avoid duplicating identical file content in reviews. Track text by logical segment, not by transport copies. Preserve full UTF-8 segments within budgets. Do not silently confirm changed routes. Protect native collaboration independently of managed tasks. Normalize only proven path equivalents and retain original operands.

## 5. Fixed decisions and discretion
Never approve automatically, guess a directory or replay uncertain input. Prefer safe failure on conflicting evidence. Helper names and test placement are local choices. No open decisions.

## 6. Verification and documentation impact
Exercise native protocol peers, subscriber withdrawals, tool summaries, model updates, text limits and frontend outcomes. Run formatting, scoped tests, Clippy and independent review. Update current runtime and presentation rules where externally observable behavior changes; no architecture or ADR change.
