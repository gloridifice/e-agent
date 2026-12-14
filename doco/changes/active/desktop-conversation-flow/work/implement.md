# Implementation design

## 1. Baseline and goals
Desktop live/transcript.rs projects waiting and child notices into scrollable items. ui/commands.rs appends every new tab. Integrate with existing local typography, selection and motion changes without replacing them.

## 2. Overall approach
Keep semantic token usage in the runtime and share compact formatting between clients. Use native desktop hit targets, layout, theme and the active workspace. Place fixed child and waiting rows outside the list.

## 3. APIs and data model
Extend shared session child snapshots and updates for model and elapsed time. Guard queue edits by submission identity, current controller and eligibility; reject stale requests. Update paired protocol compatibility. No new persisted desktop state.

## 4. Algorithms and rules
Reuse hidden settlement and detach with fresh keys, keeping dock position. Busy sessions remain open. Preserve raw Markdown and drag selection. Separate scheduling from waiting presentation and deduplicate by submission ID. Keep true waits and errors visible.

## 5. Fixed decisions and discretion
Click copies, Ctrl-click or double-click opens supported targets. Child results are summaries only. Component details follow native style. No scheduler priority changes.

## 6. Verification and documentation impact
Check desktop session transitions, queue and child reductions, links and integration builds. Synchronize presentation, interaction and shared IPC contracts. No change to architecture ownership.
