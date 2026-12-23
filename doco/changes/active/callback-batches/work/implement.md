# Implementation design

## 1. Baseline and goals
At 4be2ff0a, e-server delegation/delivery.rs reserves four command results at most. delegation.rs formats prompts and Pi bridge payloads; e-adapter-pi subagents.mjs separately formats Pi callbacks. The shared actor publishes task returns on entry. Receipt and settlement prove delivery, not visible output. No changes to these paths were pending at branch creation.

## 2. Overall approach
Keep the server authoritative for batch membership and callback outcomes. Reuse the existing lead task ID as the stable delivery group key. Carry it through task return events and stored display facts to both clients. Derive membership from reservation, not timing, adjacency or animation. Track silent outcomes in the shared actor, not in each UI.

## 3. APIs and data model
Extend callback payloads with the original display label from task registration, keyed by task ID. Preserve the ID and agent even if no label exists. Use escaped, bounded label data in both formatting paths. Propagate the group key on each callback row, defaulting missing historical keys to independent rows. Store a display-only silent outcome associated with its batch, never an assistant or model input message. Keep history projections and reconnect snapshots consistent; follow repository versioning rules for any IPC or storage changes.

## 4. Algorithms and rules
Raise the reservation cap to 16. Preserve the existing same-run, binding, ordering, byte and single-child constraints. Account for labels in serialized size. Do not wait for additional completions. Start outcome tracking only for correlated callback work; record any nonblank visible assistant output or actual tool invocation through final settlement. Only normal confirmed consumption with neither qualifies, regardless of the command exit code. No notice on failed, uncertain, cancelled or timed-out delivery. Keep receipt semantics unchanged.

Project one trailing localized notice for a consecutive sequence of silent outcomes. Move it after the newest silent batch; clear it on visible reply or tool activity in that sequence. A user message seals the preceding sequence. Replay must reproduce these boundaries. Show each batch separately with normal outer spacing, about 4 px internal gaps on Desktop and no blank lines within a batch in TUI. Preserve individual links, status, timing, return motion and single-row layout. No headings, frames or folding.

## 5. Fixed decisions and discretion
Batch identity and notice deduplication are independent. No prompt policy changes, forced replies, retries, or cross-batch visual merging. Private type names, layout helpers and localized English phrasing are discretionary.

## 6. Verification and documentation impact
Exercise 16+4, byte cutoff, mixed results, child labels, tool use, blank replies, failure and user boundaries. Compare live and reopened Desktop and TUI views. Update current runtime, interaction and presentation contracts and storage documentation when applicable. No change to architectural ownership or ADRs is expected.
