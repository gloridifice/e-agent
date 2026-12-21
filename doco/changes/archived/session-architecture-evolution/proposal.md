<!-- doco:lifecycle v=1 created-at=2026-12-15T09:58:00Z completed-at=2026-12-15T14:35:21Z archived-at=2026-12-21T07:28:46Z -->
# Share session protocol handling and clarify state ownership

## Purpose

The terminal and native desktop consume the same service stream but independently decide how to attach, validate a snapshot, advance a cursor and correlate a reply. A new message can therefore recover differently after a disconnect. On the service side, several modules implement methods on one large actor and can change the same lifecycle and scheduling state. On desktop, prepending history shifts the array positions used by Preview, folds and scrolling. Some consumers also recover business meaning from formatted English text.

Give each of those decisions one owner. A client should be able to add a view without implementing the wire protocol, a backend should be able to report a capability without changing every scheduler, and a reader should be able to load earlier messages without losing their place. Keep the existing same-user service and the single serialized authority for each conversation.

## Scope and acceptance

Deliver in four increments, with behavioral checks and measurements at each boundary:

1. **Share client behavior and type cross-boundary facts.** Both live frontends use one headless session client for attachment, replay, history cursors, control and request correlation. The same input trace produces the same shared facts or rejection in both clients. A failed snapshot cannot partially replace the current view; a lost reply never causes a resend or clears a newer draft. Store and transmit structured tool facts, and return typed storage conflicts. Changing display text cannot change state. Existing histories remain readable; ambiguous legacy outcomes stay unknown.
2. **Keep one actor, divide ownership.** Isolate subscriptions, scheduling, binding transitions, operation barriers, task delivery and recording. Distinguish backend support, negotiated binding evidence and current operation eligibility. Verify takeover, handoff failure, cancellation, worker loss, task receipts and shutdown under interleaved events. No second writer, weakened evidence requirement or newly enabled provider operation is allowed. Production module and dependency checks must pass without exemptions.
3. **Preserve message identity through incremental updates.** Use scoped message keys and revisions for history, live updates, tool enrichment and view targets. Both frontends preserve semantic ordering and source text while retaining their own projectors. Desktop separates composer, transcript, viewport, Preview, gallery and motion state. With identical-looking items, concurrent streaming and upward history prefetch, the same surviving item stays selected and anchored. Ordinary appends and prepends do not require a full transcript replacement.
4. **Enforce boundaries and measure results.** Separate offline inspection, guarded maintenance and leased writes behind storage interfaces. Confirm that offline tools and fixture modes remain independent of native workers. Add bounded, opt-in, content-free diagnostics and repeatable cross-client scenarios. Compare dependency graphs, build costs and deterministic projection work before recommending any physical package split.

The intended contract changes are common validation and failure semantics for both clients, typed local history metadata with a compatible storage upgrade and matched local IPC versions, identity-based view restoration, and explicit ownership and measurement rules. Keep exported history, model handoffs, the DSH wire protocol, CLI behavior and provider permissions unchanged. Document only delivered boundaries and contracts in the [current architecture](../../../architecture.md) and owning specifications.

**Non-goals:** no new agent, UI feature, universal renderer, plugin system, network service, distributed actors, event-sourced database or rewrite. No automatic creation of `e-client` or `e-store` packages. No general audit cleanup or expansion of the browser replica into a service client. This change does not complete or supersede the original service rollout, shared frontend features or desktop benchmark campaign.

## Result

The terminal and Desktop now share one validated IPC client while retaining their own view projectors. Conversation authority remains in one actor with scoped owners for subscriptions, bindings, scheduling, operations and task delivery. Durable tool facts use a compatible schema v17 upgrade and matched local IPC v34. Keyed updates avoid replaying unchanged content during streaming and paging, and replacements restore surviving durable view targets. Offline inspection, guarded publication, catalog refresh and workspace maintenance use separate storage access paths.

Windows acceptance passed against isolated client and native process fixtures, older and current private stores, the unchanged architecture gate, seven real-PTY scenarios and the packaged CLI pair. Opt-in diagnostics were verified disabled, enabled and saturated. The matched Desktop workload reduced full view emissions from 16 to 1 without losing content or suffixes. The dependency and build comparison did not justify extracting either module into a package. No hosted provider, physical-terminal matrix or compositor latency qualification is claimed.
