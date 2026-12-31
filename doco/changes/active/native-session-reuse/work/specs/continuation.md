# Shared parent continuation — target contract

Proposed changes to [context handoff](../../../../../specs/runtime-and-adapters.md#conversation-context-handoff) and [session interaction](../../../../../specs/interaction-and-sessions.md). These are not current capabilities.

## Eligibility and ownership

- Opening or browsing a saved conversation MUST NOT contact its native session. On an eligible send, keep the current compatible live binding. For an ordinary cold start or switch back, prefer the best verified compatible native head owned by this e conversation and destination. Do not search other conversations or use `latest`. A temporary or restricted execution context MUST NOT acquire a saved parent's history.
- The e service MUST verify a settled application boundary and coverage. The adapter MUST verify the exact native identity, workspace, effective branch or equivalent revision, settled state and live launch conditions. A resume request/acknowledgement alone is insufficient. An adapter unable to prove these facts MUST NOT send new work to that native session.
- Establish new process, operation, control, permission, MCP, memory and callback scope on reattachment. No old pending request, credential, permission grant or operation can become live again. Replayed native observations are private verification input, never new events or authorizations. Explicit local compaction must survive restart and exclude pre-cut native contexts. Verified native compaction is not itself a reason to discard an otherwise valid continuation or to export the summary.
- The application MUST supply only the context missing after verified coverage, using the current history policy, capacity guard and delivery ledger. If the suffix cannot be represented without overlapping a checkpoint or exceeding the available window, use the existing fresh handoff where safe. Never hide unsupported cases by submitting the message to both workers.

## Acceptance scenarios

### A. Live and cold

Run one ordinary turn. Reconnect with the worker still alive: no launch, no replay. Repeat after actual idle retirement and after restarting the service: opening is lazy, the first eligible send uses the exact session, and its outgoing input omits the old prompt. At the provider, unique previous prompt, answer and new prompt occur once each in the uncompressed case. Repeat across another cold boundary. Prove the actual native method/identity and the effective input; an answer claiming to remember is insufficient.

### B. Switch away and back

A handles turn 1, B handles turn 2, A handles turn 3. A reuses its original head and gets the missing B exchange once as reference, not turn 1 or an old reference wrapper. Reopen A and send turn 4; there is no repeated handoff. A failed preparation cannot displace the live source, reorder queued messages or consume an undelivered return. Verify the same behavior for two same-text turns with distinct identities.

### C. Pressure and changes

Exercise history larger than a display page, partial pages, repeated native compaction, concurrent appends, rollback, fork, wrong cwd or account, incompatible tool/guidance/memory scope, model or effort refusal and a missing or truncated store. Verify native context only with sufficient evidence; a valid native summary need not be exportable. A local /compact command followed immediately by shutdown and a switch back must not restore the excluded prefix. Fresh fallback must preserve the expected summary, gap and tail. Verify no overlap even if the native head is older than the application checkpoint.

### D. Side effects and uncertainty

Include a tool and result, consumed steering, standalone and bundled callbacks, both receipt orders, a missing receipt, failed persistence, interrupt, cleanup failure, repeated disconnect and an unverified background task. Replayed calls, approvals and historical echoes MUST NOT generate new admissions, actions, usage, transcript rows or callbacks. A known stale candidate followed by confirmed cleanup permits at most one fresh preparation for that submission. A transport loss or uncertain write never triggers automatic resend. Preserve the existing explicit new-send recovery after retirement.

### E. Capability and privacy

For each profile, test unadvertised capabilities, changed versions, disabled persistence and missing authentication. Verify bounded, noninteractive failure without login, trust escalation or probing with a model prompt. Test two e conversations in the same checkout, two linked worktrees, cloned history, temporary and delegated sessions, changed memory authorization and retired bindings. Check that endpoint tokens, native IDs, paths and transcript bodies never enter diagnostics. Record reuse, fresh and held outcomes separately with reasons.
