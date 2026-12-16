# Design

## Baseline and goals
The merged observation projection produces typed command references. Use them without changing how agents run.

## Overall approach
Consume live calls before Preview compaction and correlate results by activity within a binding, including the delegated worker loop. Never inspect summaries, replay history or retain full command lines. Recognize direct Git worktree operations and common options/quoting, not arbitrary scripts. Verify candidates against the project's porcelain list; never infer ownership of every new checkout. Reconcile moves and stale rows only with positive evidence. A bounded background queue serializes best-effort updates through Store. A bounded drain after actor shutdown preserves accepted updates on normal exit. Require a direct successful invocation for add, never the success of an enclosing compound command. Reject shell expansion markers even inside quotes. Keep bounded short-lived unmatched claims for explicit same-project move chains. A successful creation starts a fresh registration lifetime whereas adoption cannot overwrite an owner. Keep rev-parse identity independent of porcelain list availability. Read ownership counts at attachment and on invalidation, and through Inspection for closed desktop rows.

## APIs and data model
Create a private optional table on a tracking write, not on the critical schema migration path. Store one row per project and stable Git registration in application SQLite, updating the checkout path even across successive moves, including conversation owner and optional creating task. Use the existing task ledger for historical delegation and ChildTaskStatus for live association, not a second task state machine.

## Algorithms and rules
Explicit admission supplies branch or basename, inserts only unowned linked trees, and ends use through ChildSettled. Never redirect missing destinations or treat tracking as authorization. Preserve known mismatches and existing workspace/trust checks; absent Git evidence is not a mismatch. Report failures as warnings.

## Fixed decisions and discretion
Extend shared snapshots and updates for both clients. Desktop project virtualization must count agent rows (not commands) in scrolling, selection and clipping. Reuse text motion, reduced motion and hover actions. Apply refreshed index counts to disconnected rows only. Local helper names are discretionary.

## Verification and documentation impact
Update current storage, runtime, interaction, presentation and architecture contracts. Verify with real Git fixtures, focused Rust checks, formatting, Clippy and independent review.
