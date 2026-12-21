<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-16T05:00:37Z archived-at=2026-12-21T07:25:15Z -->
# Cursor Agent compatibility

## Purpose

Let terminal and desktop users send ordinary work to the installed Cursor Agent, under the same application conversation and delivery ownership as existing local backends. `e cursor` selects Cursor without changing the existing default. Cursor is the native Cursor CLI, not Cursor IDE, Grok Build, or an HTTP inference route.

## Scope and acceptance

- Use the official ACP v1 subprocess with native credential discovery, sandbox and policy. No installation, account operation, credential substitution, implicit approval or fallback. Verify native Windows launch and authentication failure with an isolated home and no account.
- When Cursor refuses an untrusted workspace before the first prompt, let the controller cancel or explicitly trust that directory and send the pending message in either frontend. Cursor owns persistent trust. This decision never grants tool or MCP permissions.
- Activate only on eligible send. Verify retained native multi-turn context, correlated streamed text and tool activity, safe one-time approval, cancellation, route verification, cleanup, and a real shared-service history reopen. Fail closed on unsafe or unsupported actions including native continuation and managed delegation.
- Discover and select Cursor in both frontends. Preserve exact model identities when the native session advertises them; no assumed model IDs, catalog-derived confirmation or fabricated availability. Preserve existing state, same-user IPC fencing and application history handoff both ways.
- Verify the implemented flow through a hermetic peer and separately through an authorized, isolated Cursor account before marking the change complete. Do not treat a fixture, real unauthenticated handshake, or dry run as authenticated acceptance.

## Result

Both frontends support Cursor Agent through the shared service, with fresh ACP sessions, model selection, application history and explicit workspace trust. Cancel is the default. Only the submitting controller can authorize Cursor to remember trust for the reviewed directory and send the pending message. Native credentials, trust storage and tool policy remain with Cursor.

Windows acceptance used the official CLI with the existing login as explicitly authorized. The workspace and application state were isolated, not the native account. Hosted checks covered persistent trust, streamed contextual turns, the exact advertised current model, a one-time tool review, cancellation, cleanup and read-only history reopen. Switching to a different model and failure cases were tested with a hermetic peer, not hosted inference.
