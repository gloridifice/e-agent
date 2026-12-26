# Implementation design

## 1. Baseline and goals
Clean worktree from 49837b18. The main checkout's unrelated Bot edits are excluded. In e-server, shared_session/presence publishes sampled status; actor/tasks drives delegation/delivery, while actor/bot manages assignment ownership separately. Existing observation has no atomic batch signal. The storage task ledger and both native strips already distinguish commands and children.

## 2. Overall approach
Publish a replaceable live batch handle through presence. Only the target actor owns its completion sender. The observer clones the current receiver under a short registry lookup, validates saved identity and owner scope, reserves a ledger row and listens in its own event loop. No command channel, target lease, worker, timer or target-side subscriber list. Reuse the existing callback queue and its correlation and uncertainty boundaries.

## 3. APIs and data model
Both tool transports expose e_session_watch(conversation_id,purpose), e_session_unwatch(watch_id), e_session_watches(). Bound active waits, purpose and recent results. Return already_idle or unavailable without reserving, reject policy violations. Use a reserved session_watch ledger target without a child, command quota or schema migration. Store registration metadata and a separate terminal payload. Distinguish invalidation from a terminal uncertain target. Extend the versioned local task projection without exposing target identity to visitors.

## 4. Algorithms and rules
Reduce the target only after each actor transition and scheduling pass. Keep one stream until real work drains. Fold run, recovery and background evidence, capture the committed watermark before the next actor event and close exactly that stream. Sender loss is uncertain. Ignore passive watches when deciding target settlement. Keep owner receivers until completion, cancellation or retirement, deduplicate by target and batch, serialize terminal and cancel transitions. Preserve binding, local-controller and Bot project guards. Do not restore from the ledger. Use callback entry and silent history only for ordinary users; project Bot work without exposing coordination.

## 5. Fixed decisions and discretion
One-shot, event-driven, observation only, no automatic replay or new model authority. Existing actor, storage and frontend boundaries are fixed. Local names, icon choice and bounded limits are discretionary. Blocked: none.

## 6. Verification and documentation impact
Check scoped storage, service, companion, transport and UI behavior, including races and negative cases. Exercise isolated native peers and hidden rendering where available. Run workspace formatting, Clippy and Doco validation. Synchronize architecture, runtime, interaction, storage and presentation contracts. No README or ADR change.
