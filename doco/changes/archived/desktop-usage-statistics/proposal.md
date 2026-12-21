<!-- doco:lifecycle v=1 created-at=2026-12-21T03:59:55Z completed-at=2026-12-21T05:20:55Z archived-at=2026-12-21T07:27:26Z -->
# Desktop usage statistics

## Purpose
Show where local conversation execution time, tokens and reported costs go without opening individual transcripts or confusing consumption with subscription limits.

## Scope and acceptance
- Open a native, localized settings-style window globally or for one conversation. The global overview and ranking share date, project, model and metric selection. Show a stacked area trend by agent or model, a top three with a route to the full searchable ranking, and one-click session drilldown.
- Show the session's observed models, token breakdown, time allocation and flat turns. Jump from a round to its highlighted timeline, inspect calls and switch to model or tool analysis. Support pointer and keyboard navigation and small windows.
- Query the local service over same-user IPC, independently of loaded transcript pages. Keep unknown, partial and unsupported values distinct from zero. Never infer a bill from quotas, duplicate inherited branch history, or expose host statistics to visitors. The bundled desktop mock shows a rich sample and never supplies live data.
- Verify the bundled mock on Windows using native hidden input and screenshot review. Verify isolated service writes and readback after Desktop and service restart. Hosted verification requires an approved route and is separate from offline native verification.

## Result
Desktop ships the native overview, conversation ranking and execution details, with a bundled mock and a settled-turn ledger read through the local service. The ledger does not backfill older history or infer a bill from subscription quota. Pi supplies observed token, model-call and cost measurements; other adapters expose supported timing and tool observations only.

Windows hidden keyboard and pointer acceptance passed. The installed Pi CLI used an isolated loopback model and the actual service to record two turns, three model calls, 381 tokens and two overlapping reads. The rebuilt Desktop showed the same records after both Desktop and the service restarted. Scoped Rust tests, formatting, Clippy and Doco checks passed. No hosted route was authorized or exercised.
