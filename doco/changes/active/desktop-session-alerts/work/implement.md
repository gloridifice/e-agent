# Implementation design

## 1. Baseline and goals

Planning baseline: `b5b6c93f`. The APIs below are proposed, not shipped.

- [Agent events](../../../../../crates/e-runtime/src/agent/mod.rs) and full session updates already carry decisions and submissions. [Desktop live](../../../../../crates/e-desktop/src/live.rs) reduces them for attached conversations only. Neither these updates nor [window feedback](../../../../../crates/e-desktop/src/desktop/notifications.rs) should become a second source of alerts.
- [Actor work](../../../../../crates/e-server/src/shared_session/actor/work.rs) resolves a busy interval, including queued work and recovery. It also includes housekeeping and defaults to completed. [Actor activity](../../../../../crates/e-server/src/shared_session/actor/eligibility.rs) groups several waits under Blocked. Neither a busy interval ending nor an idle transition proves a user run succeeded.
- The [activity hub](../../../../../crates/e-server/src/shared_session/activity.rs) coalesces changes before sequencing. The [client monitor](../../../../../crates/e-client/src/activity.rs) publishes another latest-value view. The [current contract](../../../../specs/runtime-and-adapters.md#session-activity-stream) allows status and elapsed time but not decision or outcome metadata. Extending that contract requires an explicit wire change.

## 2. Overall approach

Publish the latest actionable decision and confirmed result beside activity for ordinary main sessions. Reuse the existing local IPC and mounted LAN readers, authorization, limits, reconnects and host selection. No additional connection, event queue, full attachment or actor keepalive. The server owns facts, e-client derives semantic changes, Desktop applies focus and preferences, and exactly one output adapter may present a reminder. Sidebar state and unread rules remain independent. Neither slot drives settlement, callbacks or agent observation.

This is a latest-value contract, not guaranteed delivery of every transition. A request withdrawn before observation needs no reminder. Two results coalesced before observation yield only the newer one. Different conversations never share a slot.

## 3. APIs and data model

Extend [Sample](../../../../../crates/e-runtime/src/session_activity.rs) and the server's live projection with two optional fields:

| Field | Payload | Lifetime |
| --- | --- | --- |
| `decision` | `DecisionAlert { revision: u64, kind: Approval or Question }` | First eligible outstanding request. Clear on withdrawal, resolution or loss of visibility. |
| `outcome` | `OutcomeAlert { revision: u64, kind: Completed or Failed }` | Last confirmed terminal result. Keep through subsequent work until replaced or the actor retires. |

Use separate nonzero monotonic counters per actor incarnation and audience. Retain the decision counter across an empty slot. Keep request identity private to the server. Do not serialize prompts, paths, labels, commands, error text or raw request IDs. Compare projected slots as well as activity when publishing. A slot-only update must produce a diff without resetting elapsed time or exposing changes to a hidden local decision through LAN revisions or redundant frames.

Use the existing host, exact mount grant and revision, conversation ID and actor stream for deduplication. Route native clicks by stable host, authorized workspace and saved conversation, not a tab key or actor lifetime. Keep only bounded in-memory tracking for live rows and outstanding notifications.

`Sample` rejects unknown fields. Coordinate the local IPC version and LAN ALPN change with all readers, including the visiting proxy and direct client. Require matching endpoints on upgrade; do not silently fall back to deriving outcomes from status. Validate slot shapes and maximum snapshot and replacement diff sizes against the [LAN frame bound](../../../../../crates/e-runtime/src/lan/streams/activity.rs).

## 4. Algorithms and rules

### Server projection

1. At the [actor loop](../../../../../crates/e-server/src/shared_session/actor.rs), reuse work settlement and queue arbitration. Capture the resolved outcome independently of whether an agent has a one-shot work watcher. Require evidence of actual main-session work, not the default success of a busy interval. Publish once after final settlement, not on intermediate success with a queued successor. Skip uncertainty, user interruption, retry, child completion, private housekeeping, model switches and compaction. Never rebuild slots from stored transcript history.
2. Select the first visible, unanswered human approval or question in UI order, including eligible child decisions under the parent. Compare stable request identity, not just kind. Replacing A with B increments the revision even when both are approvals and activity remains Blocked. Exclude auto-approved, owner-private and unrelated waits. Project the first eligible visitor decision separately using [remote decision filtering](../../../../../crates/e-server/src/shared_session/remote/projection/decisions.rs) before serialization. Preserve [mount checks and revocation](../../../../../crates/e-server/src/shared_session/remote/link/activity.rs).
3. Keep current catalog eligibility and retirement deadlines. An uncatalogued session has no routable alert yet. A temporary local session can retire quickly; if a reader only sees removal, invalidate pending decisions, never invent completion. Do not retain tombstones or delay retirement for reminders.

### Client projection

1. Derive changes while applying validated activity frames in e-client, before Desktop can skip intermediate views. For a fresh connection, reconnect or new grant, sequence zero seeds both baselines silently. A new live row after that barrier can alert on its first populated slot. Never compare revision numbers across actor incarnations. Reject stale reader generations. On a sequence gap or disconnection invalidate the affected scope and rebaseline silently.
2. When only sibling mounts change on the same transport, inherit baselines solely for unchanged live grants at the same revision. Compare their replacement snapshot against inherited values; do not baseline away an intervening change. Wake the local activity monitor on service activation rather than relying solely on its retry delay. Do not bypass the initial snapshot barrier for fast startup failures.
3. Expose current candidates and invalidations through the existing coalesced view, with the baseline distinction retained. Desktop consumes each observed revision once, even when disabled or suppressed. A vanished decision clears only its matching pending alert. When both facts advance together, prioritize the eligible outstanding decision and consume the older result; do not play two sounds or resurrect a result after resolution. Actor retirement alone does not invalidate an already delivered result for a still-accessible saved conversation.

### Desktop policy and adapters

- On the UI thread, `reduce(change, focus, preferences)` yields show, remove or no effect. Background or minimized: all enabled kinds. Foreground: only decisions outside the visible conversation. Never replay on focus or preference changes. Remove stale native entries on viewing, replacement, disabling or loss of access. Keep native and audio I/O outside actor locks.
- In General, reuse [Segments](../../../../../crates/e-desktop/src/ui/menus/settings/voice.rs). Default to Off. Stage the same mode selection in initial setup until confirmation. System shows shared event switches, permission status and a test action. Ask in context, not at startup. Sound only shows the same switches, cue selection, volume and preview. Off hides details without resetting preferences. Persist only in Desktop state. Linux offers only Sound only and Off (default); omit System entirely. Do not link a Linux notification backend. Report denial or device failure locally; never silently switch modes.
- Windows and macOS adapters implement `show(target, kind, labels)` and `remove(target)` using OS sound and quiet settings. Use locally resolved project and conversation labels with a generic fallback. Validate click tokens and current access, restore the running window and navigate normally, reopening closed tabs. Observers remain observers with the existing control-request path. Never decide, claim control or cold-start. Expire tokens at shutdown.
- Sound only implements asynchronous `play(cue, volume)` using E-owned cues. No banner, native notification permission or extra playback in System mode.

## 5. Fixed decisions and discretion

Two independent slots on the existing activity stream, latest-value delivery, audience filtering, shared focus policy and mutually exclusive modes are fixed. Internal Rust names, native bindings, cue assets and styling are local choices. Verify packaged Windows identity and macOS authorization and callbacks early.

## 6. Verification and documentation impact

Use scoped settlement, activity, LAN and policy checks plus real packaged Windows and macOS workflows in [tasks](tasks.md). Measure startup and fast retirement gaps explicitly. On delivery update architecture, runtime and adapters, presentation, interaction and sessions, and configuration and storage contracts. No ADR or README change planned.
