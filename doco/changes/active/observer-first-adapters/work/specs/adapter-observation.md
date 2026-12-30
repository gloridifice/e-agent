# Observer-first native sessions

## Scope and current contracts

Target for this change only. It revises [runtime and adapters](../../../../../specs/runtime-and-adapters.md), [session lifecycle](../../../../../specs/interaction-and-sessions.md#session-lifecycle) and [event surfaces](../../../../../specs/presentation.md#event-surfaces) after delivery. Keep the [admission requirements](../../../../../specs/agent-admission.md), [delivery ledger](../../../../../specs/configuration-and-storage.md#application-transcript) and [task ownership](../../../../../specs/configuration-and-storage.md#application-task-ledger).

The unit of recovery is one live native binding, not a frontend subscription, LAN link, model request or saved conversation. Apply this to all six conversation routes, including independent and Bot sessions, and to supported delegated and side workers. Preserve explicit job budgets, disposable probes and service shutdown rules. A managed command is not a new reconnectable agent.

## Requirements

### Default to continued execution

An unknown event is not a reason to stop, reject a turn or mark it busy. Handle known semantics precisely, including known fields inside an extended message. Fall back per item, not per session. Surface useful unknown tools, messages, progress and errors through existing generic views. Ignore harmless extra fields. Give one coalesced warning for lost content or failed handling. Resume precise rendering on the next recognized item. Do not forward raw frames or infer that an unfamiliar tool ran, succeeded or failed.

| Input or fault | Required behavior |
| --- | --- |
| Early, duplicate, stale or out-of-order event | Keep useful correlated facts. Isolate stale or ambiguous ones. Do not overwrite an attachment, resolve another operation or abort preparation for an extra notice. |
| Unknown one-way notification | Show a safe bounded summary if available; otherwise omit private or opaque data. Never reply solely because a field looks like an ID. |
| Request requiring a reply | Use existing policy and exact native response options. Show a review only when the request and choices are verifiable. Otherwise return the protocol's scoped refusal or unsupported response when identifiable. If no safe reply is possible, explain the blocked request and retain Stop. Never guess a grant, answer or target. |
| Invalid or oversized record | Reject the record, not the reader. Recover at the next reliable delimiter with bounded memory. Record a gap if the lost semantics are unknown. An incomplete final record is not evidence; separately assess EOF. |
| Preview, projection, subscriber, storage or capacity failure | Isolate the failed consumer. Preserve native reads, stop control, available approvals and subsequent valid facts. Mark omissions. Never truncate decision or settlement evidence into an actionable result. |
| Long reasoning, tool execution, silence or native retry | Report elapsed time or lack of progress truthfully. Neither the existing 30-minute prompt limit nor the five-minute Codex retry limit may end ordinary work. Keep deadlines for startup, individual operations, writes, cancellation and cleanup. |

### Limit intervention

Apply a denylist to interference with ongoing execution, not an allowlist of recognized events. Block only the affected action when authorization, target identity, execution boundaries, delivery safety or an explicit operation prerequisite cannot be established. Keep the rest of the session usable. Missing display details do not create such a prerequisite. Existing native permission and workspace checks still apply before first send.

For ongoing work the complete list of stop causes is: an authorized user stop within its existing scope, a confirmed boundary violation that cannot be contained by refusing the operation, or verified link loss with all three recovery attempts exhausted. A generic error, a dropped observer, a timeout or an unknown outcome is not a stop cause. Resource cleanup after confirmed exit, abandoned pre-dispatch preparation, settled retirement and explicit shutdown are not observation failures.

### Recover state without replay

Keep native activity, observation health and individual delivery outcomes independent. With live pipes, repair the observer and use supported read-only synchronization first. A later authoritative fact may close a missing transition for the same operation. If the agent proves the turn is over and safe to continue but its outcome is missing, leave the outcome unknown. Release only satisfied holds. Preserve the direct controller's fresh-send recovery path when the old delivery cannot be reconciled. Never require a restart to leave a stale display state.

When safety is still unknown, show what is waiting. Preserve drafts, queue order and routes, allow safe editing and withdrawal of unsent work, and keep explicit stop controls reachable. Do not dispatch dependent input, change bindings automatically or inject callbacks across uncertain delivery. A reconnect never repeats a prompt, tool action, decision, command, delegation or callback.

### Recover the original link

Only a confirmed loss of communication with a potentially live agent starts an episode. While retaining its process and any working direction, make at most three additional attempts, waiting 0.5 s, 2 s and 5 s respectively after detection or the preceding failure. Show attempt and limit. A timeout of a single operation, stalled UI, missing event, local storage error or failed observer rebuild cannot start this clock.

Success requires a usable link and positive same-session and current-work confirmation, including a confirmed end during the gap. Reset the budget only then. On the third failure recheck ownership and loss before requesting verified cleanup of that agent alone. Report confirmed stop or unverified cleanup separately from delivery. If the agent has already exited, drain outstanding evidence and report the actual outcome or uncertainty without launching a replacement. Stop, retirement and a new native binding supersede stale recovery work. Attaching another frontend does not reset or cancel retries.

## Boundaries, errors and compatibility

- Replace the current live Pi fail-closed *stream* behavior for individual malformed or oversized records and equivalent failure paths in the other adapters. Keep strict validation of the record itself, control messages, decision correlation, outbound frames and startup evidence. Do not relax client IPC or LAN framing.
- A local heartbeat, elapsed timer, queued input, cached idle status, assistant text or missing tool row cannot establish settlement. Preserve native distinctions such as Antigravity's verified daemon versus unconfirmed detached work.
- No permission expansion, changes to Stop All or Force End scope, or automatic replacement on detach. No new service, persistent raw stream, user configuration or promise to reattach a physically severed stdio pipe.

## Acceptance scenarios

### A1 — Forward compatibility

Send early extension messages, unknown roles and tool names, new fields, duplicate replies and an out-of-order result. Interleave a bad JSONL line and a split oversized line with valid output. Verify bounded warnings, a usable generic view, no false lifecycle changes, the same PID and native session, a correct final reply and a second prompt processed once.

### A2 — Decisions under pressure

Keep a known review open during a flood, an unknown notification with an ID, an unsupported reverse call and an ambiguous authorization. Check the native reply trace: no invented grant, no stale answer, at most one correct answer per live decision. Verify Stop remains responsive with a stalled consumer and no raw payload reaches diagnostics, history or visitors.

### A3 — Local failure and repair

Independently lose a subscriber, fail Preview and transcript writes, interrupt the observer and exceed both former duration limits. Verify continuous draining, bounded memory, no automatic stop or link attempt, visible omissions and eventual normal handling. Restore storage; check for missing or duplicate committed records and prove the next safe input can proceed.

### A4 — Missing evidence

Withhold a display end, then provide a trusted matching turn end. The next queued prompt proceeds once. Separately lose an admission, decision or terminal receipt after possible write. A stale idle snapshot cannot unblock dispatch. Supply later owned evidence or exercise explicit recovery. Verify no invented outcome, duplicate effect, premature callback or permanent wait on optional data.

### A5 — Reconnect and exhaustion

Fail twice, recover on attempt three, then disconnect again. Check the schedule, fresh budget, original work identity, preserved decisions and write counts. Repeat with three failures, actual exit, unverified cleanup, a late success, explicit Stop and a newer binding. Verify no fourth attempt, wrong-target stop, fake resume or automatic replay.

### A6 — Isolation and client continuity

Exercise concurrent conversations, delegated work, a background command, a Bot assignment and a side question on supported routes. Lose the parent observer and later exhaust only its link. Independently owned work survives. Recovery itself never forwards results to a replacement or transfers an attempt, receipt or grant. A later user-directed delivery of proven unsent data is a separate operation. Compare local Desktop and TUI during degradation, reattachment, recovery and stop. Check drafts, status, next-send behavior and absence of duplicate warnings.

## Current-document impact

After verification, synchronize the changed runtime, interaction and presentation contracts and the [architecture](../../../../../architecture.md). Document ongoing adapter compatibility checks in agent admission. Keep current storage and authority guarantees; no schema migration is intended.
