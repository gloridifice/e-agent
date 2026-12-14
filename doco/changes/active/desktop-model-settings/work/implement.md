# Implementation design

## Baseline and goals

Clean baseline e139f87. Replace the Settings and Models branches of ui/menus.rs with dedicated GPUI surfaces, keeping existing open, dismissal, route and effort paths.

## Overall approach

Keep transient page, cursor, capture and action state on Desktop; initialize by exact route and guard against catalog refresh. Group by backend and provider, not model name. Keep the two columns independently scrollable. Keyboard capture belongs to the active overlay only.

## APIs and data model

Use desktop Saved for language, default Chinese, with bilingual desktop labels and no translation of user content. Extend port Command/Event with route-specific preference edits and confirmed preference metadata. live/catalog.rs currently projects shared config read-only.

## Algorithms and rules

Serialize edits on the driver, reread latest TOML and patch only startup or affected marks, preserve unrelated fields, atomically replace before publishing, report failures. Reuse runtime exact mark semantics. Use in-memory fixture preferences. Never infer an explicit default from the last used route. No service protocol changes.

## Fixed decisions and discretion

Use the existing service boundary and shared route identities. Widget composition is local.

## Verification and documentation impact

Check fixture behavior, scoped desktop tests, formatting and Clippy. Update desktop interaction and storage contracts. Component layout and helper names are local choices; no open decisions.
