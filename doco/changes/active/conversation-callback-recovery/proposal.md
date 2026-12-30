<!-- doco:lifecycle v=1 created-at=2026-12-30T03:18:07Z completed-at=- archived-at=- -->
# Recover pending callbacks with the next user message

## Purpose

Losing the parent Agent currently cancels healthy delegated workers and removes queued returns. A live child can even cause the service to report unverified cleanup. Switching Agents or reopening the conversation can also make a finished result ineligible for delivery. The user then has to reconstruct the work or risk asking for it twice.

Let the conversation keep independently running work and confirmed, unsent results. The native binding still owns its execution resources, tool authority and delivery attempts. Distinguish losing sight of a running parent from losing that parent. Repair the former in place. After actual failure, a callback must not wake the parent; the next user turn should see the results from its first inference.

## Scope and acceptance

- Give delegated children (including manual delegation), Pi background commands and one-shot session watches one ordinary conversation callback policy. Retiring a failed parent does not cancel independent children or lose their progress, reviews, cancellation controls or history. A controller can continue without waiting for child completion. Native resources that actually died are not treated as still running or successfully completed.
- Unfamiliar events and display failures do not suspend healthy delivery. During genuine link recovery, hold new offers and preserve in-flight claims. The adapter makes at most three additional attempts to reconnect to the same work. On success reconcile the original attempts and resume normal scheduling if safe. Reconnecting never resends a callback, clears a user pause or requires a new message by itself.
- After a confirmed parent failure, final loss of the binding or an unresolved outcome that requires a fresh send, retain confirmed, unsent results, including those already queued. Do not start a model turn. The next direct ordinary user message carries every eligible ready result as separate, untrusted context in **one** native input. No preliminary callback, later catch-up turn or synthetic user text. Show the original message and distinct callback entries. Work completed after the send resumes normal delivery once the message enters the parent.
- A new user send may select another Agent in the same conversation, including an intentional handoff. Only proven unsent result data can follow it, under a new destination claim. Persist that data across actor retirement and service restart. Reopening alone sends nothing. Preserve producer identity; never transfer an old attempt, credential, tool grant or receipt.
- Do not repeat an attempted input, a possibly delivered result or the underlying work. Explicit discard, Stop All and confirmed Force End must still suppress the affected returns, including late completions. Preserve ordinary healthy Steering, idle callbacks and user pause controls.
- Verify temporary observation loss, successful reattachment, exhausted recovery without a conversation-wide stop, the first native input, actual child survival, restart, cross-Agent handoff, late results, cancellation, crash boundaries and live versus restored display. Update the architecture, scheduling, interaction, presentation and storage contracts on delivery. The new persistence format needs a coordinated upgrade; do not resurrect historical unreconciled results.

This changes the shared application task pipeline, not independent sessions, native provider subagents or private Workspace Bot assignment notifications. It does not keep processes or live watch subscriptions through a service restart, replace Pi's native Bash with a host shell, or imply that an unknown operation stopped.

## Result
Pending — not completed.
