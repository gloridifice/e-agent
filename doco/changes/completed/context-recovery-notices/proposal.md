<!-- doco:lifecycle v=1 created-at=2027-01-01T05:42:49Z completed-at=2027-01-01T06:09:00Z archived-at=- -->
# Context recovery notices

## Purpose
Saving an e checkpoint or a recent-turn boundary does not mean the running agent switched to that context. Reporting a fallback immediately after Pi compaction suggests that native context was lost even when the same session continues.

## Scope and acceptance
Keep the normal native compaction result. Do not announce recovery when saving a checkpoint, preparing a binding, continuing natively without a reduced handoff, transferring full history, or rejecting input. On admission of an actual e summary or a handoff with omitted history, inform local Desktop and TUI users once. Give an omission priority over a summary; report actual complete turns carried after the gap when known, and make clear the original history is available. Localize in all seven supported languages. Preserve errors, native session eligibility, handoff contents, storage, local manual compaction controls and visitor privacy. No adapter changes, extra inference or data migration.

## Result
Delivered local recovery notices on native admission rather than checkpoint writes. Desktop and TUI translate summary and partial-history notices in seven languages. Local IPC 74 requires matching clients and service; LAN and stored history are unchanged. Pi resume, reduced and summary handoffs, visitor projection, locale checks and installed Pi/Codex terminal compaction scenarios passed.
