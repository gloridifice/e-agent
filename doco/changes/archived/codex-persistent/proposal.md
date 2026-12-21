<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-16T15:06:48Z completed-at=2026-12-21T08:05:33Z archived-at=2026-12-21T08:05:36Z -->
# codex-persistent

## Purpose
Codex can advertise `persistent` alongside fixed reasoning levels. Users need to distinguish its long-running behavior without guessing which CLI versions, models or accounts support it.

## Scope and acceptance
In both native effort pickers, mark an advertised Codex `persistent` option with ∞ and a localized long-task hint. Keep the exact id for selection, preferences and native confirmation. Do not synthesize the option for older catalogs, change Pi, or introduce a new command. Verify a routed selection against the app-server protocol, exercise discovery and switching on the upgraded CLI, and check the picker behavior. Document the distinction in the existing presentation contract.

## Result
Both pickers annotate Codex's advertised option without changing the route ID.

Verification: The TUI page tests, Desktop picker default test and `codex_native` shared-routes fixture passed. Codex CLI 0.178.0 advertised the option for GPT-6.3 Astra, confirmed switching away and back, and completed one live read-only turn. The 0.173.0 control did not advertise it. An isolated TUI and service ran three loopback turns with `persistent`, `high`, then `persistent` and verified the outgoing requests.
