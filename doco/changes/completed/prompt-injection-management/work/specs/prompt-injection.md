# Prompt injection target contract

## Scope and current contracts

This is the target for interactive parent bindings, not a description of current behavior. Extend [runtime and adapters](../../../../../specs/runtime-and-adapters.md), [interaction and sessions](../../../../../specs/interaction-and-sessions.md), [configuration and storage](../../../../../specs/configuration-and-storage.md) and [presentation](../../../../../specs/presentation.md). Preserve their admission, authority, privacy and recovery rules except for the narrow scheduling and advertisement changes below.

## Requirements

### Ownership and composition

| Source | Editable from | Registered by | Applies to |
| --- | --- | --- | --- |
| Common | Desktop or TUI | Server | Eligible main sessions, including those without a frontend |
| Desktop | Desktop | Desktop | Desktop-controlled main sessions only |
| TUI | <code>/customprompt --tui</code> | TUI | Terminal-controlled main sessions only |

Apply both relevant texts in order, not as alternatives. Omit whitespace-only content. Preserve the supplied body rather than interpreting it as commands, macros, a path or a format string. Do not implicitly propagate instructions to managed children, model probes, isolated title/dictation requests or side questions. Keep user text out of errors, debug logs, tool output, application conversation history, history handoffs, queue previews and update notices. Native agents necessarily receive the selected content; this is not secret storage.

Default master, delegation, background and chart switches to on. Master off suppresses all three custom texts and optional guidance, including reply formatting and Desktop image suggestions. Keep necessary history trust, workspace verification and tool-result boundaries independent of these switches. Keep tool definitions, permission checks and actual rendering unchanged. Delegation includes eligible alias and lifecycle instructions. Background covers `e_command` and `e_spawn_session` independently according to availability. Charts affect `echart` guidance only, not local Markdown image guidance. No SVG option.

### Editing

Desktop exposes only common and Desktop texts. Use localized labels that explain scope and lazy application, read-only built-in previews, and a single Save for the page. Edits are private drafts; disable Save while unchanged or saving. Master off disables subordinate controls without destroying values. Confirm before discarding unsaved changes. A failed or conflicting save retains the draft and reports the error. Saving a cleared editor removes that contribution. Fixtures use memory only.

Terminal commands replace the selected field immediately on successful acknowledgement, even when injection is currently disabled. Parse `--tui` only in the option prefix. Support `--` to end parsing so a body may begin with a literal option. Preserve internal spaces, trailing text and subsequent lines. Reject missing or blank bodies, duplicate or unknown options and attachments without changing settings or sending input. Bare <code>/customprompt</code> and <code>/customprompt --tui</code> show usage, not an implicit erase. Explain both forms in completion and help. Do not require or start a native worker to save. Neither client rewrites the other frontend's text.

### Binding lifetime

Build a snapshot at actual startup, including cold continuation, replacement after failure and agent switch. Do not launch for a history view. A live reconnect, tab selection or observer does not replace a worker. Selection of a different controlling frontend applies at the next ordinary dispatch, not retroactively to work already admitted. Keep the submitting frontend's scope for accepted queued work across detach and takeover.

A saved change invalidates only affected scopes. At **dispatch**, not editor submission, check that the active snapshot is current. Do not steer a new input into an old run or interrupt it to apply settings. Let owned tasks, callbacks and reviews settle first. While a stale head is waiting on callbacks, allow only those otherwise eligible callbacks to drain ahead of it. Preserve explicit pause, resume and stop decisions. Do not transfer tasks or binding-local commands. Coalesce edits made before preparation. If already switching agents, register once on the destination instead of restarting the source first.

Only a successful configuration-driven replacement produces a localized, centered notice (Chinese: `提示词配置已更新，Agent 已重新启动`). The notice is local presentation, not a native message or a replayable history record. Never report success merely because settings were saved.

## Boundaries, errors and compatibility

Keep the native section, frame, launch and history budgets. Reject invalid settings and oversized fields before saving; never panic, silently truncate or substitute the other scope. Keep unsupported DSH WebSocket input untouched. Use experimental DSH ACP only with its existing evidence and workspace constraints. Fail closed if safe replacement or history continuity cannot be established. No forced resend on uncertainty, reconnect or recovery.

## Acceptance scenarios

1. **Scopes.** Set common `C` from TUI and Desktop `D` from Desktop, then TUI `T` via `--tui`. Desktop gets `C,D`; terminal gets `C,T`; an eligible independent main session without a frontend gets only `C`. An observer cannot contribute. Changing common in Desktop is visible from TUI after save and restart. A Desktop-only edit leaves a running TUI binding clean and vice versa.
2. **Controls.** Without config, Pi gets eligible command guidance but Codex does not. Disable delegation without losing links; disable charts without losing image suggestions. Master off retains the saved values and mandatory safeguards. Children, unsupported transports and isolated operations receive no optional parent injection.
3. **Editing.** Exercise both locales, multiline Unicode, option-like text inside the body, invalid input, unsaved dismissal, a lock failure and two clients editing common text concurrently. No invalid operation sends an agent prompt, overwrites unrelated fields or reports false success.
4. **Reuse.** A clean second turn, same-agent model change, no-op save and reconnect reuse the snapshot. A history view starts nothing. A cold activation or switch takes the latest inputs once. Verify the native payload, not just the preference display.
5. **Drain.** Save twice while a task runs with a queued user send. The old snapshot remains in use for its completion callback. The queue neither deadlocks nor steers into the old run. Resume a paused callback explicitly. After settlement one replacement uses the latest text, produces one notice and sends once with history intact.
6. **Races and failure.** Exercise takeover, changed configuration during preparation, cancellation, failed launch and uncertain cleanup. No stale candidate authorizes a send. No success notice on failure, no leaked text and no lost or duplicated input. An explicit subsequent attempt can recover through normal guards.

## Current-document impact

After delivery synchronize the four contracts above and the architecture's frontend/service boundary. Do not present this target as shipped behavior before implementation.
