# Implementation design

## 1. Baseline and goals

Clean `a81c87a` in the dedicated worktree. The routed shared-session launch plans prepared `history::publish_handoff`, a bounded public-index derivative. `LiveTranscript` owns correlated admission and stores original rather than wire user input. It clips finalized assistant records for existing readers. SQLite coverage is binding-scoped. DSH has its own separate path.

## 2. Overall approach

Create a private model view over the same leased conversation and record IDs. Page at a fixed source watermark, render chronological escaped JSON lines, and tie delivery to the existing handoff ledger without generating a public artifact. Check the combined prompt against transport limits on candidate readiness, before binding replacement, and repeat the check immediately before durable admission. Render only stored semantic records; never include reasoning, arguments, results, attachments, synthetic inputs or binding notices.

## 3. APIs and data model

Use private companion/MCP actions `history_search` and `history_read` behind the live binding and ordinary accepted run checks. Search returns IDs and filterable metadata; reads use UTF-8 byte offsets and bounded page sizes. Raw tool fields must not cross a binding without an explicit permission decision at that boundary. Add a private full assistant text column only when needed, written with the record and not read by the public/Preview projections. Branches preserve the text but do not copy snapshot links.

## 4. Algorithms and rules

Use a conversation checkpoint with a monotonically advancing covered watermark and observed source watermark. Only qualify a native continuation when its exact head and effective coverage can be verified. A fresh binding consumes the checkpoint and all following records; a compatible continuation receives only the missing suffix. Checkpoint selection and commit must compare the source watermark and preserve complete recent turns. Capacity-driven summarization must run in an isolated tool-free inference route; the candidate remains uncommitted until the new summary and retained tail fit.

## 5. Fixed decisions and discretion

No guessed context window, guessed native coverage or silent fallbacks that drop records. The initial assumption that the service could qualify full model budgets and export a mapped native checkpoint is not met:

- Pi 1.10 exposes `firstKeptEntryId` in its persisted format and advertises a model window. The application has no complete mapping from that native entry to application turns spanning other agents and inherited JSON, or a pre-run accounting path for the effective system prompt and tools. Reuse only a sealed, unchanged Pi session without native compaction. A seal ties settled coverage to the persisted last admitted wire input and response.
- Codex 0.172 generated schema exposes a thread compaction start request and post-run `modelContextWindow`; the thread compaction item has an ID, not exportable summary/coverage. Existing reopen checks qualify the thread ID and workspace, not its exact effective context head. Advance compatibility past the old artifact-based handoff so new leases do not silently inherit that truncated reference.
- Antigravity 1.5.22 advertises no capacity or compaction export in its ACP v1 initialize result. Its CLI offers offline conversation compaction, not a qualified ACP export. An isolated installed probe gets `Authentication required` on session creation; stdio tool calls are tested with the ACP fixture only. This adapter also bounds response accumulation before finalized text reaches storage.

Deliver transport preflight and explicit errors independently; do not invent a budget or a summary. Follow up with evidence from each native target before enabling model-budget decisions. A tool-free fallback needs an expressly qualified existing inference route, a complete-turn watermark mapping and a post-summary fit check. Do not route private transcript to a new service for a budget or summary. Raw snapshot reads also need a separate one-time controller grant identifying the record, field and active binding/run; attachment or prior native tool consent cannot confer that grant. Until that flow exists, expose text and metadata only and report unavailable or permission required.

## 6. Verification and documentation impact

Exercise long chronological histories, exact text after reopen, original input storage, size failure before native delivery, cross-binding routing, and history access boundaries. Run targeted owner tests, installed-native loopback acceptance where available, formatting and Clippy. Update current runtime and storage specs only for delivered behavior.
