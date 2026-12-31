<!-- doco:lifecycle v=1 created-at=2026-12-31T07:42:51Z completed-at=- archived-at=- -->
# session-state-machines

## Purpose
A pending preview once made Desktop offer Steering even when the parent was idle. That shortcut was corrected, but the session still has many places to infer what can happen next from independent facts. Move lifecycle behavior to typed states with explicit transitions. Keep foreground execution, input delivery, task callbacks and binding recovery independent, so a busy service need not imply a running parent. Do not assume the reported pending submission was caused by any particular server hold.

## Scope and acceptance
- Replace complex session lifecycle branching with event-driven Rust trait states that own phase-specific data. Coordinate them through the existing serialized session actor. Keep the kernel's authoritative evidence rules and each subsystem's exclusive ownership; no parallel shadow state.
- Derive common composer capabilities from authoritative session facts. Desktop, terminal and mobile retain their interaction contracts. Idle with background work or waiting previews offers normal input; genuine active turns support follow-up intent, and live compaction forces AfterTurn. Acceptance, dispatch and consumption remain distinct.
- Demonstrate correct handling of queue ordering, route changes, replies and withdrawal, deferred steering, cancellation, uncertain delivery, callback wake-up, reconnection and stale events. No spurious sends, duplicate consumption, cross-controller access or lost holds. Confirm the real idle-with-work workflow and exercise representative error paths.
- Preserve external behavior, IPC/LAN formats, persisted data, control authority, adapter semantics and bounded execution. Keep enums for facts, events, effects, wire data and simple classifications. No general framework for unrelated state machines, protocol redesign, frontend restyling or wholesale adapter rewrite.

## Result
Pending — not completed.
