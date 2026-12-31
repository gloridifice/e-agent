# Desktop Bot activity

## Baseline and goals

Baseline: master `08eb574f`. The actor owns execution, decisions and delivery. Use the ordered evidence already consumed by Desktop, not a second lifecycle or a new RPC. See `doco:session-state-machines`, [architecture](../../../../architecture.md#workspace-bots), [watch semantics](../../../../specs/runtime-and-adapters.md#cross-session-observation) and [presentation](../../../../specs/presentation.md). The ordinary activity registry excludes coordinators. Never attach to a target, wake a Bot or poll a catalog for this badge. Before the first coordinator subscription, show only supported assignment evidence and the existing unread count. A closed tab with a retained live subscription continues to supply facts.

## Overall approach

In [live.rs](../../../../../crates/e-desktop/src/live.rs), project the local Bot's parent at the existing status publication boundary **before** reducing to ordinary `Status`. `ChildrenOnly` loses task kind and can mask an agent error; `Working` includes barriers and queue preparation. `e_runtime::composer::ComposerMode` is input policy, not display evidence. Keep ordinary state and input behavior intact.

## APIs and data model

Proposed Desktop-private `BotParent` value: independent attention (decision, connection/recovery/run failure or none) and foreground (thinking, tool or none). Publish changed values through the keyed `port.rs` event path, retain only the latest in [chat.rs](../../../../../crates/e-desktop/src/desktop/chat.rs), and feed equivalent evidence in fixtures. A coordinator connection error invalidates stale decisions: `disconnected()` can also set Blocked, but this is rank 14, not 15. While connected use the current decision/Waiting and recovery predicates even for observers without a local action panel; preserve a current error even with children. Suppress stale settled outcomes on fresh work. A live Running status, open live turn or compaction means foreground; use a read-only accessor on the existing [project.rs](../../../../../crates/e-client/src/conversation/project.rs) turn facts, excluding queue-only `busy()` and control barriers. Treat custom status alone as insufficient. Use active tool timing from the current live projection before Bot row filtering, never text, saved history or the last tool name. Reuse `Transcript::timing_tools` where current and scoped to the live attachment. Tool preparation alone is not a call. Any active parent tool wins; otherwise show thinking, including streaming and gaps. No foreground during a parent decision, failure or disconnect. A target alert does not stop the parent.

Apply synchronized replacement, rebind and disconnect through existing session identity fences. Clear retired foreground/tool evidence and disconnected child rows, use the connection alert, then rebuild from the new live snapshot. Keep surviving tasks only from the owning session's authoritative projection. Never derive counts from reply text, callback history, queued input or avatar state.

## Algorithms and rules

Replace `AssignmentActivity` and the cycle in [bot.rs](../../../../../crates/e-desktop/src/ui/bot.rs) with a pure presentation summary, conceptually `summarize(parent, assignments, children) -> BotSummary`. Derive badge, ordered hover lines and avatar mood from that value. Pass parent foreground separately to [tasks.rs](../../../../../crates/e-desktop/src/ui/bot/tasks.rs) for the transcript. Names and helper placement are discretionary. No retained timer, count cache, extra subscription or transcript scan per frame.

1. Adapt `assignment_states` to retain target ID. Visit newest records first, claiming each target before filtering by owner, Running state and matching Stop fence. Preserve synchronized row / activity stream / live catalog precedence, including hidden targets. Discard a disconnected target's synthetic Blocked and fall through to independent live evidence. A mismatched Stop fence excludes the run; absence of Stop alone does not, since intervention can revoke control before settlement. A management handle alone, stale persisted row without live evidence, superseded dispatch or later manual work is not current work. Classify each eligible target once: blocked, failed, working (including ChildrenOnly) or inactive. Rank 12 means a live failure on a still-owned Running assignment. Clear it on live recovery, loss of evidence, replacement or settlement. Exclude terminal Failed, Uncertain, Stopped and cancelled records from every assignment count, even before result delivery. A failure that settles immediately may appear only in Status or the result, not flash in the badge. `!delivered` is not a pending-work test: retired or rejected results can remain undelivered. No sticky error or timeout. Status panel rows keep their broader semantics.
2. Use the coordinator's unfiltered `SessionState.children` from both Children and Callback updates. Skip `ChildTaskStatus::returning()` before classification. A `watch_target` counts once by target ID, excluding current assignment targets; all other active commands and child agents count by task ID, including retries only once. Never add a watch to jobs. Callback pause alone does not finish a live watch; completion, cancellation or removal does. Do not infer liveness from a later target turn. Rank 8 is defensive only: the current Workspace Bot cannot delegate or start background commands through [tasks.rs](../../../../../crates/e-server/src/shared_session/actor/tasks.rs). Exclude the /btw command, which is a side exchange, not a child job. Service admission normally prevents overlap; deduplication also protects mixed snapshots.
3. Select the first nonempty row below, not a rotating subset. Hover shows all applicable categories in the same order, localized in English and Chinese, with exact positive counts even for one. No titles, arguments, errors or watch purposes. Coordinator alerts are mutually exclusive; decision wins. Use the connection-specific label where applicable.

| Rank | Sidebar | Count |
|---|---|---|
| 15 | MessageCircleQuestion · parent needs input | — |
| 14 | CircleAlert · parent failed or disconnected | — |
| 13 | MessageCircleQuestion · blocked assignments | targets |
| 12 | CircleAlert · failed assignments | targets |
| 11 | Wrench during tool use, otherwise Brain | — |
| 10 | Existing working spinner | working targets |
| 9 | Ear | watched targets |
| 8 | ListTodo | background jobs |
| 0 | Empty, no tooltip | — |

## Fixed decisions and discretion

Use [icons.rs](../../../../../crates/e-native-ui/src/icons.rs) and its Lucide asset convention, reusing Brain, Wrench and CircleAlert and registering missing glyphs. Use warning for decisions and error for failures, distinguishing assignment alerts with a count even at one. Replace the fixed 36 px overlay with a content-sized nonshrinking badge; truncate the name before clipping counts. Bind a multiline plain-text tooltip only to that badge, not the avatar or empty space. Keep unread counts out of the tooltip. Preserve avatar interactions, unread count and tab geometry. Sidebar and tab avatars follow the winner: Wait for decisions, Error for failures, Think for thinking, Work for tools, assignments and jobs, Idle for passive watches. The floating header follows the coordinator alone. Retain existing Done/Idle/Sleep fallbacks without a trailing check. Remove badge cycle state, deadlines and crossfade, not spinner animation or live data updates. Only the tail uses the foreground glyph with the existing three dots and spacing. Check both `BotFrame::tail` and the surrounding [conversation layout](../../../../../crates/e-desktop/src/ui/conversation.rs); `session_working()` includes ChildrenOnly and must not reserve an empty tail for background-only work. Reduced motion freezes spinner and dots without delaying transitions. Keep tool details private.

## Verification and documentation impact

On delivery update [presentation](../../../../specs/presentation.md) together: waiting feedback, check, rotation, emoji and tail rules. Preserve [unread accounting](../../../../specs/interaction-and-sessions.md#workspace-bots), ordinary session indicators, other frontends and public contracts. No schema or migration. Verification is in [tasks](tasks.md).
