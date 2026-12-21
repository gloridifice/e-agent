<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-18T04:45:11Z completed-at=2026-12-21T08:31:11Z archived-at=2026-12-21T08:31:15Z -->
# desktop-approval-preview

## Purpose
Desktop currently flattens a permission request into prose and gives both decisions equal emphasis. Make the source, requested operation and extent of a grant easy to compare before clicking.

## Scope and acceptance
Use the production standard decision surface for a repeatable offline command review. Pin the action, scope, requester and distinct deny/allow controls; keep complete literal details independently scrollable with the existing keyboard controls. Verify hidden rendering, narrow layouts, deliberate clicks and inert Enter. Document how to launch the sample. Keep existing live decision semantics, workspace trust, policy, settings and terminal behavior unchanged.

## Result
Delivered a repeatable offline approval fixture using the standard Desktop decision surface, with pinned request identity and distinct one-time decisions. The development guide documents its launch and use.

Verification: In a hidden Windows fixture at 1500 × 1000, the review showed source, action, scope, reason and literal command; Enter left the decision open. Separate Deny and Allow once clicks dismissed the fixture without running the command. A temporary 80-line request at 900 × 700 scrolled with Page Down while source, action, scope and decision buttons stayed visible. All processes reported hidden. Desktop build and workspace formatting passed.
