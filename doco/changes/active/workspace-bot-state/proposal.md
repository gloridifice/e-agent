<!-- doco:lifecycle v=1 created-at=2026-12-26T06:09:52Z completed-at=- archived-at=- -->
# workspace-bot-state

## Purpose
Persist a single long-lived local coordinator for a project rather than relying on the in-memory web demo.

## Scope and acceptance
Add an opt-in Bot backed by a real saved conversation. Linked Git checkouts share an identity; unrelated projects never share memory. Creation is idempotent. Store name, appearance, visibility, bounded explicit memories, global allowed routes with notes, and durable associations to independent conversations. Locate the latest assignment by stable work and role or by conversation, including outside recent history. Recover after restart without replaying work. Local Desktop can manage this over negotiated IPC. No remote management, delete-Bot command, automatic mining, embeddings or project files.

## Result
Pending — not completed.
