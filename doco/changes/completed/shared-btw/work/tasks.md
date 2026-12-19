# Execution tasks

- [x] 1.1 Add typed protocol, durable ordered display records and isolation.
  - Acceptance: Pending, completed, failed and interrupted rows replay in place; forward history, model selection and retrieval omit both halves.
- [x] 1.2 Run independent restricted requests on the session actor.
  - Dependencies: 1.1
  - Acceptance: Use the confirmed route and frozen context. Three concurrent workers settle out of order without steering, mutating, escalating, creating tasks or waking the parent. Reject unsupported launches and a fourth request.
- [x] 2.1 Route both clients through the service and retire the old Pi question path.
  - Dependencies: 1.2
  - Acceptance: Completion, validation, draft retention, grouped Desktop rendering, copy, animation, stable reading position and TUI replay follow #27.
- [x] 3.1 Synchronize current contracts, run scoped checks and obtain independent S acceptance.
  - Dependencies: 2.1
  - Acceptance: Verify #27 workflows, review failures and record evidence and platform limits.

## Verification

- 1.1: Windows, `cargo test --locked --offline -p e-agent --test pi_shared -- btw` verified admission order, failure replay and interruption after forcibly restarting e-server. `-- checkpoints` verified a side question received the confirmed Pi summary and retained tail, without its markers reaching native compaction, cross-agent handoff, cold reopen or public history. Eight e-server tests (`storage::context::tests history::context::tests upgrade storage::tests::tool_facts`) passed, including history search/read denial and schema upgrades. Adjusted upgrade expectations to v23 and exercised each transport's actual capacity instead of assuming Cursor and Antigravity have the same limit.
- 1.2: `pi_shared -- btw` held three workers alongside a busy main turn, rejected a fourth, allowed the main turn to finish and released the workers in reverse order. `-- receipts` and the service architecture checks passed. Windows PTY runs used the candidate `4edf4c0` clients and service with local model responses. Pi exposed read/grep/find/ls and Claude Code 2.1.185 exposed Glob/Grep/Read; both read synthetic files. Codex rejected an attempted patch in its read-only sandbox; no file appeared. All three returned only the final answer and handled another ordinary prompt. Pi's second question excluded the first exchange.
- 2.1: Hidden Desktop mock captures covered command completion, pending and final Markdown. The live Desktop history/takeover test verified two local subscribers, interrupted replay, dictation isolation and original-draft rejection before native activation. Eleven TUI `shared_` cases passed. Windows fixtures and captures are in the external btw-qa directory.

- 2.1: S verified three Desktop themes, tab isolation, copy and selection, stable scroll, grouped updates, fourth-draft retention, and Pi TUI concurrency, restart and isolation. In a separate hidden Desktop mock run, submitting <code>/btw</code> with a 4.6 KiB paste attachment showed the removal prompt and retained the text, reference and file card (external btw-qa/attachment-1797690052683).
- 3.1: S returned **No-go** on `4edf4c0`: Pi's HTTP 400 diagnostic was lost at settlement. The strengthened `pi_shared -- btw` case reproduced that failure before the fix and passed after it, including replay. The implementer reran S's loopback scenario with explicit failure assertions: `SYNTHETIC-FAILURE` was visible immediately and after forced service restart, absent from model requests and export. Concurrency, interruption, history tools, compaction, checkpoint reuse, Codex blocked patch and Claude restricted read passed again. Evidence: external btw-qa/reason-recheck runs 1797689873481, 1797689873486 and 1797689808016. Formatting and scoped Clippy passed with existing warnings. Windows only, no hosted providers.

- 3.1: Independent S re-acceptance returned **Go** for `3cf905b`. S verified the original failure block and single restored diagnostic after forced restart, main conversation continuity, history and model isolation, compaction and checkpoint reuse against the Windows Pi loopback captures and requests (external btw-qa/S2, `full.log`, `fail-replay.log`, `compact-only.log`). The first-round Desktop evidence still applies; the fix only changed worker settlement and its regression test.
- 3.1: On the combined tree with dev/main `2e73c5b`, rebuilt the agent and service and ran `pi_shared` separately for `btw`, `checkpoints` and `receipts`, plus the Desktop history/takeover test. All passed. An external Windows Desktop driver probe (btw-qa/combined-desktop) used a real Claude Code CLI, loopback model, local service and paired visitor. The host observed one pending then answered exchange between two main turns. The visitor received the main answers without either half of the aside, live and after reattachment. After takeover, the visitor's side request was rejected with its draft intact.
