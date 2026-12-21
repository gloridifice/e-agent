# Implementation

## Baseline and goals

Add native inline quotes to the existing chat, starting at c8654c51. Desktop selection currently tracks the pane in ui/conversation.rs; content/reveal.rs retains reply TextViewState.

## Overall approach

Use settled selected_source_range and RenderedText::range_for_source on the owning reply, not clipboard text or first substring match. Reject ambiguous owners. Take an immutable visible-text snapshot on selection; validate on insertion. Bound prose to the paragraph and 300 characters per side, code to three nearby lines per side within that cap. Never silently truncate the selection. Respect existing size limits, Unicode boundaries and soft wrapping. Do not access external resources.

## APIs and data model

Use a conversation-owned citation value (stable source identity, rendered range, before, selected, after), referenced by InlineToken separately from files (ui/files.rs, drafts.rs). Preserve the pre-selection caret.

## Algorithms and rules

Keep hover timers and highlight state scoped to the live owner and cancel stale callbacks. Fade and move ~5px over 160–200ms, allow ~150ms exit grace then fade out, respecting reduced motion. Resolve a click by validating the original range, then unique context match in the same reply only; highlight for three seconds. Never use a row index alone.

## Fixed decisions and discretion

Keep a versioned, bounded, reversible reference representation through existing prompt and history paths (e-runtime PromptInput, prompt_queue, shared_session, desktop projection). Share encoding/decoding and provider formatting, not per-adapter logic. Preserve ordinary text, attachments, old drafts and non-citation messages. Use inline reference numbers with escaped structured reference data (before, selected, after) labeled as quoted material, not instructions. Keep internal source identifiers out of model text. Do not interpret arbitrary quoted content as commands, files or nested references. Malformed or missing metadata must not drop typed text or trigger navigation. Exact storage layout and helper names are local choices. No blocking design questions.

## Verification and documentation impact

Verify with native selection, composer editing, submission, history restoration and provider payload inspection. Update applicable interaction, presentation and persistence contracts.
