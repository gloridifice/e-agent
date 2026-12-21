<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:25Z completed-at=2026-12-13T11:09:08Z archived-at=2026-12-21T07:29:45Z -->
# Keep temporary model selection out of the next send

## Purpose
A client taking a snapshot during a temporary Pi Record caches the live model as its persistent route and can silently send subsequent text to the wrong provider.

## Scope and acceptance
- Keep the confirmed persistent route distinct from the current catalog and transient Record override. A late attachment, replacement snapshot and takeover must not inherit temporary model or effort.
- After restoration an implicit ordinary submission uses the baseline. Explicit user intent, queued submissions, confirmed direct command effects and backend defaults must keep their semantics.
- Prove the send destination through a regression covering a second client. No new picker or persistent format.

## Result
The actor keeps the confirmed send route separate from the live catalog. Joining, reconnecting or taking control during a temporary Pi Record no longer carries its override into an ordinary send. A two-client native fixture reproduced the leak before the fix and verified both baseline and explicit destinations afterward. Scoped Pi queue, steering, controls and Codex routing checks passed.
