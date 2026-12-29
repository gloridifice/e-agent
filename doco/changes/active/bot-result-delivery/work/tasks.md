# Execution tasks

- [x] 1.1 Reproduce the missing notification with a gated service fixture.
  Acceptance: Observe a terminal task with no wake after controller recovery on the old implementation.
- [x] 1.2 Persist and fence scoped offers and receipts.
  Dependencies: 1.1
  Acceptance: Only a winning transition creates pending work; stale scopes, duplicate claims, historical outcomes and unconfirmed notification attempts cannot wake a Bot.
- [x] 1.3 Drain on live eligibility and preserve control boundaries.
  Dependencies: 1.2
  Acceptance: Busy and paused Bots defer unattempted offers. Stop All retires them. Control recovery on the same live binding delivers once.
- [x] 2.1 Verify the implementation and synchronize current contracts.
  Dependencies: 1.3
  Acceptance: Isolated service, storage, formatting, lint and Doco checks have recorded outcomes.

- [x] 3.1 Checkpoint successful merged dispatches and offer live uncertainty warnings through scoped delivery.
  Acceptance: Isolated promotion then worker loss delivers one warning with prior evidence; status survives restart without re-offer. Success, cancellation, pause and retirement keep their fences.
- [x] 3.2 Diagnose shared native dispatch failures without content.
  Acceptance: Distinguish failure paths with available local binding, operation, run, slot and time; verify storage, module boundaries and current contracts.

## Verification

- On 266541ea with the gated continuation fixture, the target completed while the controller was absent. The coordinator reattached, took ordinary input and settled, but the fixture timed out with `missing callback 0 after owner settled`. This reproduces a loss path, not a diagnosis of the original incident.
- Passed `cargo test --locked --offline -p e-agent --no-default-features --test codex_native -- workspace-bot` twice on the final implementation. The real isolated service and deterministic Codex peer exercised controller absence, ordinary input priority, two pending results across pause and resume, controller replacement between native handoff and admission, Stop All, late completion and fresh work. The `workspace-bot-pi` mode also passed. Neither used hosted inference or user state.
- Passed `cargo test --locked --offline -p e-agent-store --features host --lib storage::tests::bot::` (14 tests) and `cargo test --locked --offline -p e-server --lib shared_session::actor::bot::` (1 test). Coverage includes concurrent claims, a withdrawn unsubmitted attempt, refusal, admission, history bounds, independent database reopen, exclusive startup recovery and missing legacy rows.
- Passed non-host store check, workspace formatting check and all-target Clippy for e-runtime, e-agent-store, e-server and e-agent (existing warnings). `doco check bot-result-delivery` passed mechanical checks. Current architecture, runtime and storage contracts updated.
- The original delivery tests covered recovery at the storage boundary. No manual replay or live deployment.

### Extension verification

- At `8c10491f`, the gated service fixture failed with `missing uncertainty warning after child loss`. After the fix, reran on `35e0001e` with the concurrent receipt-budget change present. Used `--locked --offline` and `CARGO_BUILD_JOBS=2`.
- `cargo test -p e-agent --no-default-features --test codex_native -- <mode>` passed for `workspace-bot`, `workspace-bot-pi`, `workspace-bot-reconnect` and `workspace-bot-control`. A real isolated service and scripted Codex peer queued a follow-up, settled its predecessor and lost the promoted worker after admission. The Bot received one warning with the separately identified prior reply. Exact status after service restart retained that reply, uncertainty and the admission receipt. A second chain failed explicitly; a successful chain delivered only its final reply. Verified cancellation, callback recovery denial, owner isolation, pause, scope retirement and late uncertainty.
- `cargo test -p e-agent-adapter --test dispatch` (20), scoped Pi dispatch tests (3), host store Bot tests (16), Bot actor tests (3) and service architecture tests (13) passed. Two installed Pi main/child tests passed with temporary profiles and a loopback provider. No hosted inference or user sessions. The service log test checked correlation and excluded prompt, reply and stderr markers.
- Non-host store check, `cargo fmt --all --check`, `git diff --check` and all-target Clippy for e-runtime, e-agent-adapter, e-agent-store, e-server and e-agent passed with existing lint warnings. Current architecture, runtime, interaction, storage and troubleshooting documents updated. Diagnostics are best effort, not crash-proof receipts.
