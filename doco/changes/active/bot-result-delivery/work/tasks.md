# Execution tasks

- [x] 1.1 Reproduce the missing notification with a gated service fixture.
  Acceptance: Observe a terminal task with no wake after controller recovery on the old implementation.
- [x] 1.2 Persist and fence scoped offers and receipts.
  Dependencies: 1.1
  Acceptance: Only a winning transition creates pending work; stale scopes, duplicate claims, historical outcomes and uncertain dispatches cannot wake a Bot.
- [x] 1.3 Drain on live eligibility and preserve control boundaries.
  Dependencies: 1.2
  Acceptance: Busy and paused Bots defer unattempted offers. Stop All retires them. Control recovery on the same live binding delivers once.
- [x] 2.1 Verify the implementation and synchronize current contracts.
  Dependencies: 1.3
  Acceptance: Isolated service, storage, formatting, lint and Doco checks have recorded outcomes.

## Verification

- On 266541ea with the gated continuation fixture, the target completed while the controller was absent. The coordinator reattached, took ordinary input and settled, but the fixture timed out with `missing callback 0 after owner settled`. This reproduces a loss path, not a diagnosis of the original incident.
- Passed `cargo test --locked --offline -p e-agent --no-default-features --test codex_native -- workspace-bot` twice on the final implementation. The real isolated service and deterministic Codex peer exercised controller absence, ordinary input priority, two pending results across pause and resume, controller replacement between native handoff and admission, Stop All, late completion and fresh work. The `workspace-bot-pi` mode also passed. Neither used hosted inference or user state.
- Passed `cargo test --locked --offline -p e-agent-store --features host --lib storage::tests::bot::` (14 tests) and `cargo test --locked --offline -p e-server --lib shared_session::actor::bot::` (1 test). Coverage includes concurrent claims, a withdrawn unsubmitted attempt, refusal, admission, history bounds, independent database reopen, exclusive startup recovery and missing legacy rows.
- Passed non-host store check, workspace formatting check and all-target Clippy for e-runtime, e-agent-store, e-server and e-agent (existing warnings). `doco check bot-result-delivery` passed mechanical checks. Current architecture, runtime and storage contracts updated.
- No manual replay, live deployment or integration with concurrent changes. Recovery is exercised at the storage boundary; no forced process crash at every instruction or live provider acceptance is claimed.
