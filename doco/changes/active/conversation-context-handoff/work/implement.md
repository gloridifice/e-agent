# Implementation design

## 1. Baseline and goals

Clean `a81c87a` in the dedicated worktree. The routed shared-session launch plans prepared `history::publish_handoff`, a bounded public-index derivative. `LiveTranscript` owns correlated admission and stores original rather than wire user input. It clips finalized assistant records for existing readers. SQLite coverage is binding-scoped. DSH has its own separate path.

## 2. Overall approach

Create a private model view over the same leased conversation and record IDs. Page at a fixed source watermark, render chronological escaped JSON lines, and tie delivery to the existing handoff ledger without generating a public artifact. Check the combined prompt against transport limits on candidate readiness, before binding replacement, and repeat the check immediately before durable admission. Render only stored semantic records; never include reasoning, arguments, results, attachments, synthetic inputs or binding notices.

## 3. APIs and data model

Use private companion/MCP actions `history_search` and `history_read` behind the live binding and ordinary accepted run checks. Search returns IDs and filterable metadata. A raw read requests one field at byte zero and creates a separate application review on the current controller's approval surface. Bind it to the connection generation, leased conversation, runtime and stored binding, admitted run, record and field. Consume the review once. Page the approved data by exact UTF-8 byte offset and scoped grant; revoke on expiry, control loss, cancellation, settlement or retirement. Keep raw bytes in the immutable local capture, never in Preview IPC, offline exports, automatic handoff or recursive history-tool records. Branches copy finalized model text but no snapshot links or grants.

## 4. Algorithms and rules

Use a conversation checkpoint with a monotonically advancing covered watermark and observed source watermark. Record ordinary enclosing turn boundaries with confirmed settlement; steering deliveries do not create cut points. Retain at least the most recent complete ordinary turn. For the approved application fallback, run the attached Pi model via its existing isolated text-generation companion, without native history or tools. Feed the previous summary and all newly covered application records in order; split transport-sized batches and large records without dropping bytes. A batch is provisional until the final checkpoint passes actual transport preflight and the atomic compare-and-replace. A fresh binding uses the checkpoint and every following model record; a compatible continuation receives only the missing suffix. Do not claim model fit from a transport check.

## 5. Fixed decisions and discretion

No guessed context window, guessed native coverage or silent fallbacks that drop records. The initial assumption that the service could qualify full model budgets and export a mapped native checkpoint is not met:

- Pi 1.10 exposes `firstKeptEntryId` and a model window, but does not expose an exact pre-run account of the effective system prompt, tools and native model context. Reuse is qualified only with an unchanged, uncompacted persisted head, matching workspace and launch profile, and application coverage that does not overlap a newer summary. A new seal needs a newly persisted wire input after the previous seal, not merely the same last text. A changed seal can restart fresh before commitment. Older seals without this evidence are not accepted.
- Codex 0.172 has a compaction request and post-run `modelContextWindow`, but its thread identity, turns and compaction item do not prove the effective head of the model context. Use fresh shared attachments and application branches. This does not remove native permissions, the headless thread resume checks, or offline history APIs.
- Antigravity 1.5.22 exposes no ACP budget or exportable compaction coverage. Its CLI offers offline compaction, which is not an ACP continuation contract. An isolated installed probe received `Authentication required` on session creation. Exercise the personal OAuth MCP gate and approvals with protocol fixtures; do not use personal credentials for acceptance.
- The approved fallback supports explicit checkpoints on attached Pi and automatic transport-capacity compaction of a switching submission with a qualified Pi source. It must post-check the exact destination transport using the saved input and untouched tail. No other shared backend is assumed to have an isolated inference capability. Do not substitute a normal agent prompt or add an external service.

### Pending qualification

The original assumption of a correct pre-run model-budget check remains unmet. An advertised context window is not the effective remaining budget, and retrying a model rejection after possible admission would violate no-replay. This affects model-pressure automation, cold activation when there is no qualified inference source, and exact native reuse on Codex. Recommend keeping the working transport-triggered path and extending automation only after the owning native adapter can supply pre-admission evidence. If model-window automation must ship before these APIs exist, the design owner must choose whether to approve a different already-deployed, tool-free route with independently qualified token accounting and permission to use the transcript, or defer that acceptance. No fixed window, unqualified resume, external service, or automatic retry is an acceptable workaround. Installed Antigravity acceptance requires a sanctioned test account or explicit acceptance of the fixture limitation.

## 6. Verification and documentation impact

Exercise long chronological histories, exact text after reopen, original input storage, size failure before native delivery, cross-binding routing, and history access boundaries. Run targeted owner tests, installed-native loopback acceptance where available, formatting and Clippy. Update current runtime and storage specs only for delivered behavior.
