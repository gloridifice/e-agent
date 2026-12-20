# Implementation design

## 1. Baseline and goals

Clean master a9b09c1. In crates/e-desktop/src, live.rs maps service facts into port.rs events but also emits local failures. Its failure path can append a transcript notice and emit Error for one cause. desktop.rs handles Error, Rejected and Disconnected and mixes presentation with session liveness. ui.rs draws Desktop.error at the top. ui/conversation.rs draws session.error above the footer and a separate voice_notice in the composer. Settings and device views also consume global error strings. Keep the single-delivery contract covered by doco:desktop-recovery-feedback.

## 2. Overall approach

Both adapters are private to e-desktop. Route using typed context before it is lost, not localized string matching, event channel alone or a server-selected widget. Keep source distinct from destination. No service, headless library, wire, storage or dependency changes.

## 3. APIs and data model

Normalize service events and desktop operations into a common Notification (source, semantic kind, severity, optional chat/operation identity and safe localized text). Pass that to a single client-side report(notification) path. Use the UI thread for notification state; background work keeps the existing port and subscription fences.

## 4. Algorithms and rules

- Known input validation, submission rejection, draft import and dictation feedback use one in-composer presentation for the owning chat. Preserve draft recovery and voice expiry. Do not let stale completions clear newer feedback. Keep field-specific validation and actionable component states local. Do not copy the same notice into a global slot.
- Decouple liveness, takeover, decisions and delivery state from transient display. Preserve retained transcript facts, tool failures, retry, turn outcomes and unknown-delivery warnings; do not replay them as toasts. Preserve distinct diagnostics. Only transient messages enter the fallback, not arbitrary unknown protocol payloads, history or agent text.
- All other transient feedback from either source goes to the window stack, with chat identity for background events. Do not focus or reveal a chat just to report a notification. Remove the old top banner. Check settings and other overlays for stale or obscured feedback.

### Stack

Own an ephemeral bounded FIFO per window. Visible cards have stable IDs; add newest at bottom, show up to four as space permits, promote waiting cards in order and start their deadlines only when visible. Bound pending memory (drop oldest waiting on overflow). Coalesce short bursts of identical source, scope, kind, level and text with a count and refreshed duration; never merge distinct diagnostics or chats. Dismiss or expire only the matching card. Pause its remaining time on hover. Use monotonic time and deadline wakes, not idle polling. No persisted state.

Position above window content at bottom right without layout participation, focus changes or hit interception outside cards. Fit long text and small windows, keep Close usable. Use theme and distinct icons, info/4s, success/3s, warning/6s, error/10s, lightweight entrance/exit with reduced motion. Spacing, animation details and queue cap are local choices.

## 5. Fixed decisions and discretion

Client ownership, routing, single delivery and queue behavior are fixed. Private names, function shapes and component factoring are discretionary.

## 6. Verification and documentation impact

Exercise both adapters, lifetime/queue ordering, isolation, draft and single-delivery invariants. Use actual hidden GPUI interactions and inspect frames at normal and small sizes. Include checks for hover, dismissal, expiry, typing/focus and placement; cover hard-to-trigger service events at the real desktop event boundary. Follow repository formatting and lint guidance. Update doco/architecture.md and doco/specs/presentation.md for delivered boundaries and behavior, not internal API names. No new ADR or persistent formats. No open design questions.
