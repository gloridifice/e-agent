# Implementation design

## 1. Baseline and goals

Clean `a81c87a` in the dedicated worktree. The routed shared-session launch plans prepared `history::publish_handoff`, a bounded public-index derivative. `LiveTranscript` owns correlated admission and stores original rather than wire user input. It clips finalized assistant records for existing readers. SQLite coverage is binding-scoped. DSH has its own separate path.

## 2. Overall approach

Create a private model view over the same leased conversation and record IDs. Page at a fixed source watermark, render chronological escaped JSON lines, and tie delivery to the existing handoff ledger without generating a public artifact. Check the combined prompt against transport limits on candidate readiness, before binding replacement, and repeat the check immediately before durable admission. Render only stored semantic records; never include reasoning, arguments, results, attachments, synthetic inputs or binding notices.

## 3. APIs and data model

Use private companion/MCP actions `history_search` and `history_read` behind the live binding and ordinary accepted run checks. Search returns IDs and filterable metadata. A raw read requests one field at byte zero and creates a separate application review on the current controller's approval surface. Bind it to the connection generation, leased conversation, runtime and stored binding, admitted run, record and field. Consume the review once. Page the approved data by exact UTF-8 byte offset and scoped grant; revoke on expiry, control loss, cancellation, settlement or retirement. Keep raw bytes in the immutable local capture, never in Preview IPC, offline exports, automatic handoff or recursive history-tool records. Branches copy finalized model text but no snapshot links or grants.

## 4. Algorithms and rules

Use one leased checkpoint CAS with a monotonically advancing covered watermark and observed source watermark. Adapter completion evidence is private and binding-scoped, not a presentation event or a prompt acknowledgment. Qualify Pi's active persisted parent chain and first retained application turn; use the native summary without a second inference only when its covered messages, prior summary and inherited handoff are exactly mapped and shareable. Tool bodies, thinking, opaque context edits and split-turn summaries cannot qualify this proof. A partial/open turn or ambiguous anchor is not an application cut point. Keep at least the newest complete ordinary turn verbatim; steering does not create cut points.

On successful compaction without a usable summary, persist a monotone omission boundary independently of the summary. Use the (N+1)th newest verified enclosing turn end, including tools and steering in the parent turn. N is the positive [context] fallback_turns setting (default 10). Fewer turns require no new omission. Record the receipt atomically with the cut. Keep the prior verified summary, mark the gap and append all subsequent records. No sliding window on ordinary turns. Check native deltas against the effective boundary. When a destination cannot fit the effective history, narrow the projection at whole-turn boundaries for this request only, preserving the unchanged input. Send a compact index of omitted local SQLite records (exclusive after, inclusive through) rather than local paths or raw data. When even the most recent turn cannot fit, permit an index-only history for targets with authorized search/read tools. Otherwise require at least one retained turn or fail visibly. Do not permanently shorten future larger destinations to fit one small target.

## 5. Fixed decisions and discretion

No guessed context window, guessed native coverage or silent fallbacks that drop records. The initial assumption that the service could qualify full model budgets and export a mapped native checkpoint is not met:

- Installed Pi 1.10.0 source: `agent-session.js` appends the compaction before `session_compact` and the manual/threshold/overflow `compaction_end`. `rpc-mode.js` returns the manual result without the persisted entry ID. The JSONL entry provides `id`, `parentId`, `firstKeptEntryId`, `summary`, and hook provenance. `compaction.js` can split a turn and passes native tool history through its serializer. `getContextUsage()` combines usage and local estimates, not a provider-certified next-prompt budget. Keep exact native continuation separate: it still needs a compatible unchanged seal and non-overlapping application coverage.
- Installed Codex 0.172.0 generated app-server schema: <code>thread/compact/start</code> acknowledges without coverage, `contextCompaction` item has an ID and no summary or cut, and <code>thread/tokenUsage/updated</code> reports usage and window after work. The versioned [upstream Codex compaction implementation](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/core/src/compact.rs) replaces history and emits item completion afterwards. It may retain selected user messages and insert a summary amongst pending mail; these are not an application prefix certificate. A rollout is not a uniform public export of shareable coverage, and remote compaction can be opaque. Use fresh shared attachments and preserve native permissions and offline history.
- Installed Antigravity 1.5.22 help exposes `conversations compact` for idle saved conversations with backups, not a live ACP request. The prior isolated installed ACP probe received `Authentication required` on session creation; no negotiated live compaction coverage or pre-admission budget has been established. Continue to distinguish installed observations from ACP fixture results.
- Recheck destination transport using the saved unsent input and exact tail. No extra inference or experimental sampling. <code>/compact conversation</code> is ordinary Pi custom instructions, not an application subcommand.

### Pending qualification

The original assumption of a correct pre-run model-budget check remains unmet. An advertised context window is not the effective remaining budget, and retrying a model rejection after possible admission would violate no-replay. This affects model-pressure automation, cold activation when there is no qualified inference source, and exact native reuse on Codex. Recommend keeping the working transport-triggered path and extending automation only after the owning native adapter can supply pre-admission evidence. The owner chose deterministic turn truncation instead of fallback inference. This does not establish exact model-token accounting. No fixed window, unqualified resume, external service, or automatic retry is an acceptable workaround. Installed Antigravity acceptance requires a sanctioned test account or explicit acceptance of the fixture limitation.

## 6. Verification and documentation impact

Exercise long chronological histories, exact text after reopen, original input storage, size failure before native delivery, cross-binding routing, and history access boundaries. Run targeted owner tests, installed-native loopback acceptance where available, formatting and Clippy. Update current runtime and storage specs only for delivered behavior.
