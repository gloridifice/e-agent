# Execution tasks

- [x] 1.1 Repair visible progress at Pi output boundaries.
  - Acceptance: A wait between Markdown and a tool is visible without duplicate or stale activity.
- [x] 1.2 Suspend automatic wake on user interrupt and prioritize queued work.
  - Acceptance: Completed and late results stay pending until recovery, without keeping idle services alive.
- [x] 1.3 Coalesce compatible callbacks and expose pause and resume to clients.
  - Dependencies: 1.2
  - Acceptance: One bounded command envelope has correlated settlement and controller-only resume; the live state survives reattachment.
- [x] 2.1 Verify the implementation and synchronize current contracts.
  - Dependencies: 1.1, 1.2, 1.3
  - Acceptance: Targeted checks pass; outstanding limitations are recorded.

## Verification

- `cargo test --locked -p e-agent --test pi_shared` passed, including live Markdown wait restoration on late join, interruption with two completed and one late command, observer rejection, ordinary and explicit resume, idle shutdown and both receipt orders.
- `cargo test --locked -p e-agent --test codex_native -- background` and `-- shared-children` passed. The two compatible command results reached one native turn. `cargo test --locked -p e-agent --test antigravity_native -- managed` passed.
- Focused Rust filters passed: e-server `backends::pi::adapter::` and `shared_session::actor::`, e-desktop `live::`, e-runtime `session_client` and `delegation_guidance`, and e-tui `transient_response_indicator`.
- The Pi `node --test` background and receipt suites passed for native command forwarding, single receipt and escaped batch delivery.
- `cargo fmt --all --check`, `git diff --check` and `cargo clippy --locked --workspace --all-targets` passed (existing lint warnings). Current architecture and specs reflect the changes.
- Verification used native process fixtures and the Desktop reducer, not a live provider or a rendered GUI. The original network failure was not replayed. Service and clients must upgrade together to IPC 40.
