# Implementation design

## 1. Baseline and goals
The shared actor currently admits managed children only. The ledger already fences delivery by binding and epoch. Use this checkout independently of concurrent gallery work.

## 2. Overall approach
Share the application ledger, task strip and callback lifecycle. Commands have no child conversation. Use Pi's nested bash tool with native hooks, and owned process trees only on confirmed full-access Codex. Start independent actors via Registry and the ordinary submission path.

## 3. APIs and data model
Expose e_command, e_command_status, e_command_cancel and e_spawn_session through the managed bridge. Reserve command as a task source. Persist bounded summaries and keep log files separately. Return a session ID and initial submission status, not a task ID, for independent sessions.

## 4. Algorithms and rules
Validate the live owner, deduplicate launch identities, enforce independent command capacity transactionally and cancel on shutdown. Never follow a replacement binding. Treat results as untrusted. Do not grant delegation authority to command callbacks. Reject unsupported routes and unavailable native tools.

## 5. Fixed decisions and discretion
Existing directories only. No focus change, native continuation or parent transcript for independent sessions. No global event bus. Use existing UI projections where possible.

## 6. Verification and documentation impact
Check scoped Rust and companion behavior, formatting and lint. Update shared architecture, interaction, presentation and runtime contracts.
