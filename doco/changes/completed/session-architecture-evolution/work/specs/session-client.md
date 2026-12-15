# Shared session client

## Scope and current contracts

Target for the live terminal runner and native desktop driver. Keep [shared session IPC](../../../../../specs/runtime-and-adapters.md#shared-session-ipc), [session lifecycle](../../../../../specs/interaction-and-sessions.md#session-lifecycle) and [private drafts](../../../../../specs/configuration-and-storage.md#shared-frontend-drafts). The change gives both clients the same protocol checks. It does not make their commands, retry schedules, presentation or private data identical.

## Requirements

- One subscription owns one connection incarnation, conversation, stream cursor, history cursor, control generation, active binding and bounded set of outstanding requests. A second pane or tab does not reuse them. A presence watch is not a subscription.
- Validate the complete attachment before publishing it. Initial and replacement modes require matching history and cursor. A snapshot additionally requires the declared number of state frames, records at or below its durable watermark and at most one each of child decisions, active tasks and submissions. Child decisions require a binding. Preserve repeated ordinary state events in order.
- Resume requires the requested conversation, stream, consumed sequence and history cursor. It resumes the existing projection without a fresh history page. Do not clear the binding because the resume header omits it. Apply only contiguous newer updates. The server may choose a replacement snapshot instead of resume.
- History entries are strictly increasing within a page. Older entries precede the requested exclusive cursor; the next cursor moves backward or ends paging. A filtered page can be empty and still advance. Only one older request may be outstanding per subscription. Neither a page nor a private reply advances the live sequence.
- Correlate mutations by connection and request ID, with generation and binding on the actions that require them. Keep queue acceptance, admission, consumption and settlement distinct. Expose private results only to their original owner. Inform the frontend which submission was acknowledged; never edit a composer in the protocol layer.

## Boundaries, errors and compatibility

A truncated, oversized, malformed or inconsistent preamble is discarded in full. Reject an unexpected frame, duplicate singleton, unsolicited history response or sequence gap without applying it. Close the unusable connection; an eligible reconnect uses the last committed cursor, never a mutation retry. A superseded connection cannot publish. A definitively unsent action is distinct from one whose delivery is unknown. Explicit recovery confirmation is a new fenced request, not a resend.

Keep chart advertisement on desktop and ordinary attachment on terminal, including reconnect. Preserve terminal side panes, branch and shell controls, private MCP responses, desktop dictation, background watches and each frontend's batching and focus policies. The shared client has no access to UI locks, private draft files, native processes, SQLite or provider DTOs. No fallback to an in-process conversation worker.

## Acceptance scenarios

### C1. Atomic attachment

Feed both clients the same valid initial page and then a replacement containing a partial turn, child decision, task and waiting submission. Each publishes a single coherent replacement before newer updates. Repeat with a wrong conversation, mismatched page cursor, crossed watermark, duplicated task frame, missing final frame and invalid frame kind. Neither exposes partial state or replaces a healthy source pane on failure.

### C2. Independent cursors

Interleave an older page, a private reply and a live update, then disconnect mid-frame. A retained cursor replays only the missing suffix; expiry yields one replacement. Exercise an empty advancing page, non-advancing cursor, missing update and wrong resume stream. Valid history appears once; a gap never advances the saved cursor. One pane's failed read cannot interrupt its sibling.

### C3. Request ownership

Submit, edit the draft and receive acceptance. The newer edit survives. Disconnect before another reply and reconnect with reused numeric request IDs; no old completion satisfies the new request and no action is sent twice. Transfer control during recovery, change binding during a private operation and deliver a late decision. The old confirmation and private result cannot affect the new owner. A valid takeover reply still correlates if the control update arrived first.

### C4. Client-specific effects

Drive equivalent terminal and desktop subscriptions through the same run. Verify the same logical route, queue, control, pending decisions and outcomes; verify chart advertisement, private drafts and input affordances separately. A desktop fixture opens no service or store. A presence query starts no worker, takes no control and does not keep an idle service alive.

## Current-document impact

After delivery, record the common client boundary in [architecture](../../../../../architecture.md), validation and cursor guarantees in the IPC contract, and only changed user-visible recovery behavior in the interaction contract.
