# Implementation design

## Baseline and goals

At 2541823 desktop.rs sends editor text and clears it on matching acknowledgement. menus.rs appends chosen paths. GPUI supports atomic InlineToken spans.

## Overall approach

Use per-chat numbered drafts with atomic references and a bounded scrollable strip. Read the clipboard only in a focused composer. Process local files off the render path. Reuse shared temporary-file helpers where feasible.

## APIs and data model

Keep attachment metadata and draft identities local, send a plain-text indexed path appendix through the existing command. Retain a desktop-local record of authored mappings to authorize reconstruction without trusting transcript-supplied paths. Use the existing config driver for shared byte limits and Saved for thumbnail preference.

## Algorithms and rules

Preserve selection, existing tokens and stable numbering. Removing a card clears all corresponding spans, not user files. Clear only unchanged drafts after acknowledgement. Do not silently downgrade failed imports. Reopen missing files as unavailable. Decode only bounded local images; no text preview.

## Fixed decisions and discretion

Chinese and English, no service protocol changes, no native upload. Local component boundaries and rendering details are discretionary.

## Verification and documentation impact

Check scoped desktop and affected terminal tests, formatting, lint and Windows fixtures. Update interaction, storage and presentation contracts.
