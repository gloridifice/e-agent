# Implementation design

## 1. Baseline and goals
At 464d0a4f, shared_session/actor/tasks.rs treats pending Pi receipts as a reason to reject task calls. The Pi companion and delegation_guidance.rs repeat the restriction. The existing coordinator already tracks entry independently of result reservation.

## 2. Overall approach
Authorize managed task tools by main worker ownership and an active ordinary or entered callback scope, not by a new user message. Preserve the existing standalone-session and history policies. Do not give child workers the parent bridge or grant them a second delegation mechanism.

## 3. APIs and data model
Use a borrowed active callback identity from the binding-owned coordinator or native delivery. Scope call IDs to that stable callback identity when an ordinary run ID is absent. Keep existing wire types and persisted task ownership. No parsing user-visible result text for authority.

## 4. Algorithms and rules
Match actual callback entry and lifetime, not just a queued delivery, pending receipt or completion. End eligibility at settlement or retirement. Keep duplicate suppression, execution limits, active capacity and cancellation. User instructions constraining delegation remain authoritative. Native command follow-up semantics do not change.

## 5. Fixed decisions and discretion
Main agents may decide to delegate within the user's task without another prompt. Child sessions cannot delegate. Do not change unrelated grant, workspace or independent-session rules. Helper naming is local. Blocked: none.

## 6. Verification and documentation impact
Verify one request producing two sequential managed launches via callback, a child unable to delegate, and stale or premature requests denied. Synchronize runtime, interaction and A09 guidance.
