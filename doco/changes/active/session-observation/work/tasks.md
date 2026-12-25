# Execution tasks

- [x] 1.1 Implement storage discovery and shared read-only history projection.
  - Design: [implementation](implement.md)
  - Acceptance: Exact title preference, explicit ambiguity, current workspace latest excluding self, bounded pagination, nondeleted identity checks and existing history exclusions.
- [x] 1.2 Implement shared actor status and target-scoped raw-field permissions with Pi/MCP parity and guidance.
  - Dependencies: 1.1
  - Acceptance: Observation cannot control or message targets; grants cannot cross target IDs; both transports expose matching behavior.
- [x] 2.1 Verify behavior and synchronize current contracts.
  - Dependencies: 1.2
  - Acceptance: Scoped checks run and limitations recorded, test-audit gate applied, current architecture and specs updated.

## Verification
- `cargo test --locked -p e-agent-store --lib storage::context::tests`: 2 passed; existing binding fences, field authorization and UTF-8 pages remain intact after query extraction.
- `cargo test --locked -p e-agent-store --lib storage::observation::tests`: 2 passed; cross-page exact-name preference, global ambiguity, latest ties/self exclusion, composite pagination, full-title matching with bounded display fallback, leased live reads, fixed watermarks and foreign-record rejection.
- `cargo test --locked -p e-server --lib shared_session::actor::recovery::tests -- --nocapture`: 10 passed, including the subprocess-isolated Pi/MCP observation scenario across Manual, Automatic and Full access. It uses actual HTTP bridge dispatch, saved immutable captures and a live passive target actor. Covers denial/release, exact byte continuation, foreign-target and wrong-cursor rejection, once-only release, controller revocation, no target work dispatch, and retained target lease.
- The new service regression failed before repairing the DSH exclusion bypass: two tool records were saved rather than the ordinary tool alone. The same scenario passed after removing the bypass, preserving its ordinary-tool positive control.
- Companion Node suite: 6 passed (command below). A shared disposable fixture now stages the actual runtime module names, replacing broken direct source imports; standalone transport tests intentionally run without the SDK dispatch tag.
- `cargo check --locked -p e-server --lib`: passed during implementation.
- `cargo clippy --locked --all-targets`: passed with existing repository warnings. A follow-up Clippy run also covered all targets of e-server, e-agent-store, e-runtime and e-adapter-pi. The final permission/grant integration scenario passed again after the status projection and named field-review cleanup. `cargo fmt --all` and `cargo fmt --all --check` passed; `git diff --check` passed. Final `cargo clippy --locked -p e-server --lib --message-format=json` passed. Existing repository/dependency warnings remain; no warnings were reported in the observation, history-access, presence, scheduler or MCP bridge changes. `doco check session-observation` passed without warnings.

```powershell
node --test crates/e-server/tests/pi_observation.test.mjs crates/e-server/tests/pi_managed_targets.test.mjs crates/e-server/tests/pi_receipt.test.mjs crates/e-server/tests/pi_background.test.mjs
```

## Test audit
Authoring gate applied: storage owns resolution/record scope/page semantics; the service owns run/controller/grant lifecycle and transport admission; the companion test owns actual tool argument forwarding and runner exclusion. The DSH test exercises the real preparation/capture boundary with an ordinary-tool positive control. No production injection seam or coverage-only test was added. Existing companion tests retain distinct registration, callback and background-command behavior while sharing runtime staging.

## Limitations
Latest means saved activity, not a speculative streaming timestamp. Live state is sampled metadata and an absent actor is unknown. Cross-session tools require an admitted shared parent run with a live local controller; no visitor catalog expansion is allowed. Display-name matching scans stored display metadata in the selected scope with bounded candidate memory; concurrent catalog activity can move list pages. No hosted-provider, installed-native-CLI, rendered UI or LAN-device acceptance was performed. These are explicit qualification deferrals, not claims of verified native behavior.

## Demand-driven observation optimization verification

The actor retains one initial metadata snapshot and otherwise samples only on coalesced demand, with a 100 ms minimum interval. Status waits at most 250 ms before using the prior timestamped snapshot, so mutually observing actors cannot wait indefinitely. Registry and snapshot guards are released before awaiting; existing controller/run admission and read-only capabilities are unchanged. Exact workspace filtering now runs in SQL without excluding temporary sessions from observation; ordinary exact-workspace pickers still exclude them. Latest discovery stops when descending activity falls below the newest eligible time, retaining every tied candidate across pages.

- `cargo test --locked -p e-agent-store --lib storage::observation::tests`: 2 passed, including latest ties spanning a database page and all continuation pages, temporary exact-workspace discovery and ordinary-picker exclusion.
- `cargo test --locked -p e-server --lib shared_session::presence::tests`: 2 passed, covering absent demand, coalesced refresh, throttle/select cancellation, bounded mutual waits, original sample times and actor retirement.
- `cargo test --locked -p e-server --lib shared_session::actor::recovery::tests -- --nocapture`: 10 passed, including Pi/MCP live status, existing controller/permission fencing and no target work dispatch.
- The companion Node command above: 6 passed.
- `cargo fmt -p e-server -p e-agent-store -- --check`, `git diff --check` and `doco check session-observation`: passed.

Test-audit authoring gate: extend storage's existing discovery owner for SQL/paging semantics; the presence channel owns the new asynchronous demand, cancellation and retirement invariants. No production-only test seams were added. The first storage runs exposed fixture assumptions about real activity timestamps and an intentionally unserialized temporary flag; the fixture now uses an explicit maximum activity and asserts the returned ID/workspace plus picker exclusion. No production contract was weakened.

Limitations: a busy or mutually waiting actor can return an older cached snapshot after the bounded refresh wait; its original `sampled_unix_ms` remains visible. These are scoped fixture and transport checks, not installed-native-provider, rendered UI, LAN-device or throughput benchmark qualification. Keep the change active, uncommitted and unarchived.
