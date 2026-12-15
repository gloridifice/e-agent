# Stable transcript identity and incremental views

## Scope and current contracts

Target for both native projectors and the desktop driver-to-view boundary. Preserve [event surfaces](../../../../../specs/presentation.md#event-surfaces), [layout and cache](../../../../../specs/presentation.md#layout-and-cache), [reveal and Preview](../../../../../specs/presentation.md#reveal-and-preview), [desktop workspace](../../../../../specs/presentation.md#native-desktop-workspace) and [desktop session behavior](../../../../../specs/interaction-and-sessions.md#desktop-sessions). No shared widget tree or second terminal transcript.

## Requirements

- A message has a scoped logical identity independent of array position, text, formatting, grouping and measured height. Distinguish persisted sequence, live stream sequence, submission identity, native activity identity and local-only items. One content revision identifies one source version. Visual animation alone does not change it.
- Correlated submission echoes, assistant finalization and tool enrichment update or explicitly replace the existing owner. Preserve distinct items with identical content. Do not infer a live-to-durable match from text or proximity. A grouped visual row cannot steal a member's Preview identity.
- Initial load, a validated replacement snapshot and explicit resynchronization may reset the shared view. Normal historical prepends, message additions, stream suffixes, edits, completion and eviction apply ordered changes to affected items. Preserve complete copy source and existing grouping, history and reveal rules. Full relayout for structural changes is permitted; duplicating or replaying unchanged message semantics is not.
- Track manual Preview, expanded state, last answer, selection and scroll anchors by identity. Restore the surviving anchor and its within-row offset after a prepend or regrouping. Continue following output only when the reader was following it. Do not animate restored history as new output. Preserve automatic desktop history prefetch and its existing display cap.
- The desktop owns separate session, composer, transcript, viewport, Preview, gallery and motion state per chat. Neither the service nor the shared client owns that state. A background tab may advance without stealing focus; retired tab work cannot mutate its replacement.

## Boundaries, errors and compatibility

Stale or duplicate patches, a missing base revision and late asynchronous completions cannot modify or populate caches for a different owner. Recover a patch gap from the local projector without sending an input. On eviction release unreachable keys, reverse indexes and view caches. If no identity survives a replacement, clear the stale selection and use the normal default rather than guessing by text. Never persist a live provider identifier, message body or ephemeral UI token in desktop layout settings. Continue reading legacy layouts.

## Acceptance scenarios

### T1. Prepend while streaming

Select the second of two identical tool summaries, expand a group and scroll away from the tail. Trigger multiple prefetch pages, including one that merges a boundary group, while a reply grows. The same member remains selected and expanded, its anchor stays in place after measurement, no older text animates and the reply appears exactly once. Return to the bottom and verify tail following resumes.

### T2. Replace and evict

Exercise submit → echo, preparation → tool call → result, and stream → final. Check one logical owner and exact copy source per transition. Reuse native IDs on another binding, remove the original item, then deliver an old Preview/image completion. It cannot populate the replacement. Repeat at the retention cap and after reopening an old layout.

### T3. Patch recovery and cost

Replay the same bounded workload through incremental delivery and a reference materialization. Compare final order, content, outcomes and surviving view targets. Duplicate a patch, drop one and deliver the next against the wrong base. Only the gap requires local resynchronization. Ordinary suffixes, tool updates and prepends produce no whole-transcript reset, no retransmission and no reparse of unrelated content.

### T4. Independent views

Attach a terminal side pane and two desktop chats. Change focus, swap or close one view during history loading, then replace a snapshot. Surviving drafts, picker focus, private next-send route, manual scroll and valid Preview targets remain local. The live and isolated desktop drivers obey the same view-update contract. New state ownership must not change keyboard, animation, gallery or terminal-tab behavior.

## Current-document impact

After delivery, record identity, revision and fallback guarantees in presentation, any persisted Preview field in [desktop state](../../../../../specs/configuration-and-storage.md#desktop-state), and projection ownership in [architecture](../../../../../architecture.md). Keep layout algorithms private.
