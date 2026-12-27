<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-27T03:05:42Z completed-at=2026-12-27T03:25:14Z archived-at=- -->
# agy-pending-question

## Purpose
A native Antigravity question first observed as pending can leave an open tool at turn end and block the next message. Even a recognized batch appears twice when ACP also sends its formatted text.

## Scope and acceptance
Extend the Antigravity contract to accept a first-seen pending native ask_question with structured input and its exact native presentation at end_turn. Keep other open work and ambiguous input unresolved. Suppress only the verified echo of a published question, preserving normal speech and the existing running-to-pending path. Do not derive questions from Markdown or change the shared response protocol. Verify protocol settlement, service follow-up and hidden Desktop multi-question selection, recommendations and continued conversation.

## Result
Delivered first-seen pending handoff with exact structured echo verification and removed duplicate question text on both supported paths.

Verification: The echo and missing-handoff regressions failed before the fix and passed afterwards. `cargo test --locked -p e-adapter-antigravity` and `cargo test --locked -p e-agent --test antigravity_native` passed, including checks for unrelated open work and nonmatching prose. Hidden Windows Desktop with AGY 1.5.26 showed three choices per question and recommendation marks, accepted the reviewed answers, and continued without duplicate text or a settlement hold, both directly and with the initial running notification deliberately omitted. The original session's raw notification sequence was not retained.
