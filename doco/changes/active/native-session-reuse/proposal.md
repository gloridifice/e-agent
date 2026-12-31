<!-- doco:lifecycle v=1 created-at=2026-12-31T07:48:18Z completed-at=- archived-at=- -->
# native-session-reuse

## Purpose

Keep an ordinary saved conversation on its original native thread whenever the destination can safely continue it. Today all six adapters can keep working on an attached worker, but only Pi tries to reopen a saved native session in shared service mode. After idle retirement, a service restart or a round trip through another agent, a fresh session reconstructs context from e history. That history intentionally omits some native details. Sending it again is unnecessary when the destination already has it.

## Scope and acceptance

Change the shared parent activation policy for Pi, Codex, DSH, Claude Code, Cursor and Antigravity. Selecting or opening a conversation stays lazy. On the next eligible send, prefer the existing live worker, then the same verified native session, then a fresh session with the existing application handoff. Keep the e transcript authoritative for display, retrieval and delivery. No inference is allowed just to verify a session.

- For each admitted adapter/version, a cold restart after a settled turn reuses the exact native identity. The next native input contains no history already covered. Returning to A after a turn on B supplies only the missing e context, once. Neither scenario duplicates transcript rows, tool effects, callbacks, usage or decisions. Verify both the outbound native input and what the model actually receives.
- Require compatible execution and access, the correct workspace and native owner, a settled and unchanged native context, a confirmed live route and a working new binding with current tools. An ID, an idle process, a displayed tail or a successful resume call alone cannot establish coverage.
- A known unavailable or obsolete candidate can fall back once before input, following verified cleanup. Ambiguous delivery, unresolved work, lost control or unconfirmed cleanup cannot authorize another send. Keep forced-fresh recovery, local compaction, workspace isolation and permission fences. Record the decision without exposing private data.
- Qualify each adapter independently. Preserve current Pi behavior without requiring a new vendor capability. Require real positive restart and handoff evidence for each newly enabled profile. For a blocked profile, record the missing guarantee and verify the safe negative path; do not label that profile supported or count fallback as reuse. Do not silently enable Claude native disk persistence without an approved retention policy.

No import of arbitrary external sessions, resume-most-recent fallback, native branch transfer, warm worker pool, change to native account or trust settings, recovery of uncertain work, or guarantee of prompt-cache hits. Temporary conversations, discovery, bounded workers, delegated children and side questions do not gain persistent resume. No rewrite of old transcripts or reconstruction of missing proofs.

## Result
Pending — not completed.
