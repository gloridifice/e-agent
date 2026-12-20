# Client migration baseline

Source: `c7e48bca`. These are pre-migration observations and comparison cases, not evidence for an iOS application. Existing remote-workspaces, remote-session-parity, macos-lan-support, lan-password-pairing and shared-frontend work overlaps these paths; current contracts govern.

## Production composition

Run `cargo tree --locked -p PACKAGE -e normal --target TARGET --prefix none` for each consumer independently. Inspect normal edges, not test dependencies or workspace feature unification. The following are observed workspace members and selected third-party markers, excluding the root package itself:

| Consumer | Target | Dependencies |
|---|---|---|
| e-desktop | aarch64-apple-darwin | e-client, e-frontend, e-runtime, e-server; gpui-pre, yummy-gpui, portable-pty, quinn, rusqlite |
| e-agent | aarch64-apple-darwin | e-frontend, e-runtime, e-server, e-tui; quinn, rusqlite |
| e-tui | aarch64-apple-darwin | e-frontend, e-runtime; no GPUI |
| e-client --features lan | aarch64-apple-ios-sim | e-runtime, quinn; no e-server or rusqlite, but Fleet still needs LocalHost |

Reproduce the import inventory with `rg -n 'e_server\b' crates/e-desktop/src`. The following paths are relative to that source root. All referenced APIs currently come from the server library.

| Consumers | Current dependency and continuity case |
|---|---|
| main.rs, settings.rs, crash.rs, drafts.rs | Storage environment, configuration/state roots, private directories, conversation IDs and composer limits. Must work offline without service activation or namespace changes. |
| live.rs, live/catalog.rs, live/preferences.rs | Inspection, workspace maintenance, conflict/lease errors, context, model catalog refresh, used models and config edits. Preserve exclusive offline operations; do not retry failed online writes offline. |
| live.rs | Native model discovery, installed agents and usage probes. Preserve cancellation, registration and stale-result handling; no LAN management route. |
| port.rs, correction.rs, ui/dictation.rs | Conversation ID and correction history request/reply types. Preserve filtered history and desktop-local correction. |
| desktop.rs, desktop/chat.rs | Default conversation title and usage list. Keep display semantics without requiring a live service. |
| demo.rs, ui/usage.rs, port.rs | Supported usage agents and transient quota windows, including synthetic fixture values. No fixture service or history access. |
| live/tests.rs, live/tests/lan.rs, drafts/tests.rs | Test-only storage and host resource setup; do not count as production imports. |

## Visitor comparison cases

| Desktop path today | Required observation through the direct visitor |
|---|---|
| Service pairing and recovery, Fleet directory | Manual private address, consent/cancel, remembered return, revoke, identity mismatch, bounded continuation and explicit fresh admission. No local sharing or discovery requirement. |
| Device membership and project tree | Add/remove acknowledged mounts, reject old revisions and late results, page authorized conversations, honor visibility and drop unavailable checkout status. |
| Workspace subscription | Observe history without routes, select a host model, open/create, take control, send once, stream, stop, edit permitted queue entries and answer a decision once. |
| Remote draft and delivery | Upload only at submit, preserve failed/unknown drafts, resume matching history or refresh without replay. |
| Authorized resources | File completion, attachment and image handling, tool Preview and original copy source; missing or retired resources must not open a local path. |

## Reproduction and evidence limits

Use isolated roots and the [testing guide](../../../../guides/testing.md) for service, fixture and UI checks. Build the matching sibling with `cargo build --locked -p e-agent --bin e-server`. Run `cargo test --locked -p e-desktop --bin e-desktop fixture_preferences_are_exact_and_isolated_between_drivers` and `cargo test --locked -p e-server --features lan retries_back_off_but_never_restart_the_recovery_deadline`. On Windows also run `cargo test --locked -p e-agent --test lan_service` and `cargo test --locked -p e-desktop --bin e-desktop remote_history_stays_on_host_across_desktop_takeover_and_restart`. Both LAN cases are Windows-gated at baseline; zero tests on macOS is not a pass. Compare settings, layout, hidden rows, drafts, bookmarks, history and active-lease refusal on isolated copies. Compare the desktop gallery and fixture, local and remote chat, CLI and TUI separately. Report real device and simulator evidence independently. See [scenarios](specs/client-boundaries.md#acceptance-scenarios).
