<!-- doco:lifecycle v=1 created-at=2026-12-31T07:48:18Z completed-at=- archived-at=- -->
# native-session-reuse

## Purpose

Replacing a worker should not replace the native conversation when the user continues with the same agent. Recover the exact native session after idle shutdown, service or machine restart, or a crash between settled turns. A real agent change is different: e history, not an older native thread, supplies the new agent's context.

## Scope and acceptance

Change the shared parent activation policy for Pi, Codex, DSH, Claude Code, Cursor, Antigravity and OMP. Selecting or opening a conversation stays lazy. Within an uninterrupted run of the same agent, prefer the compatible live worker, then the official restore operation for that exact native session, then a fresh session with the existing application handoff when safe. Keep the e transcript authoritative for display, retrieval and delivery. No inference is allowed just to verify a session.

- For each admitted adapter/version, a cold restart after a settled turn reuses the exact native identity. The next native input contains no history already covered. Selecting B without sending does not break A's continuity. Once B accepts input, returning to A starts a new A session with e history exactly once, even if the old A session still exists. Only this new A session can be resumed on a later same-agent restart. Neither scenario duplicates transcript rows, tool effects, callbacks, usage or decisions. Verify both the outbound native input and what the model actually receives.
- Require compatible execution and access, the correct workspace and native owner, a settled and unchanged native context, a confirmed live route and a working new binding with current tools. An ID, an idle process, a displayed tail or a successful resume call alone cannot establish coverage.
- A known unavailable or obsolete candidate can fall back once before input, following verified cleanup. Ambiguous delivery, unresolved work, lost control or unconfirmed cleanup cannot authorize another send. Keep forced-fresh recovery, local compaction, workspace isolation and permission fences. Record the decision without exposing private data.
- Qualify each adapter independently. Apply the same switch boundary to Pi, replacing its previous cross-agent return behavior. Do not require a new vendor capability for same-agent Pi recovery. Require real positive restart and handoff evidence for each newly enabled profile. For a blocked profile, record the missing guarantee and verify the safe negative path; do not label that profile supported or count fallback as reuse. Do not silently enable Claude native disk persistence without an approved retention policy.

No import of arbitrary external sessions, resume-most-recent fallback, native branch transfer, warm worker pool, change to native account or trust settings, recovery of uncertain work, or guarantee of prompt-cache hits. Temporary conversations, discovery, bounded workers, delegated children and side questions do not gain persistent resume. No rewrite of old transcripts or reconstruction of missing proofs.

## Result
Pending — not completed.
