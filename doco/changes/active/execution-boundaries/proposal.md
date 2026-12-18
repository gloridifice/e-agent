<!-- doco:lifecycle v=1 created-at=2026-12-18T09:18:48Z completed-at=- archived-at=- -->
# execution-boundaries

## Purpose
Let a feature request read-only or workspace-limited execution without starting a special kind of child. The obsolete constrained-child launch combines unrelated lifecycle, sandbox and approval concerns, while ordinary delegation no longer uses it. A normal conversation must remain usable without new approval prompts.

## Scope and acceptance
Replace the child-only launch API with an explicit execution boundary usable by runtime callers and opt-in managed tasks. Keep the live three-level approval policy from doco:permission-levels independent. Preserve normal Native behavior by default. Support verified Codex sandbox boundaries and restricted Pi and Claude tool sets; report unsupported combinations rather than claiming a nonexistent guarantee. Handle optional-detail gaps and unsupported operations locally so the owning agent can continue, without retrying work of uncertain outcome or expanding a requested boundary. Keep existing workspace validation and lifecycle guarantees. No fourth approval level, new persistent settings, forced switch of running sessions, OS permission changes, or claim of universal filesystem or network isolation. Acceptance requires observed normal and constrained execution, refusal without parent loss, and independent QA before integration.

## Result
Pending — not completed.
