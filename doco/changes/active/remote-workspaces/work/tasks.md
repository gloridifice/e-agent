# Execution tasks

- [x] 1.1 Establish the headless client and host-qualified identity, directory and reconnect model.
  - Acceptance: Same-name hosts and equal conversation IDs cannot collide. Bookmark persistence and stale-link rejection satisfy [scenarios 2 and 6](specs/lan.md#acceptance-scenarios). Local IPC and fixtures remain usable.
- [x] 1.2 Implement and qualify secure device transport and password primitives.
  - Acceptance: Real loopback QUIC mutual ML-DSA proof, required hybrid group, wrong pin, password budget, expiry and key persistence verified before network exposure. See [scenario 1](specs/lan.md#acceptance-scenarios).
- [x] 1.3 Implement observer admission, revocable control leases and link-aware idle shutdown.
  - Acceptance: Exercise cold observer, explicit transfer, stale request, disconnect, return, preemption, timeout, slow reader and empty-link liveness at the actor/service boundary. Preserve local behavior in [scenarios 3 and 4](specs/lan.md#acceptance-scenarios).
- [x] 1.4 Establish the server workspace registry, authorized directory, host model and file lookup.
  - Acceptance: Empty and historical roots, exclusions, temporary roots, identity changes, paging and unauthorized conversation IDs are covered as in [scenario 2](specs/lan.md#acceptance-scenarios).
- [x] 1.5 Establish bounded authorized resource publication, retrieval and upload staging on A.
  - Acceptance: Enforce [scenario 5](specs/lan.md#acceptance-scenarios) at the server boundary including preview redaction, containment, deduplication, abandoned uploads and cleanup.
- [ ] 2.1 Bind local desktop presence, authenticated network admission, discovery and host management to the service.
  - Dependencies: 1.1, 1.2, 1.3, 1.4
  - Acceptance: [Scenarios 1 and 4](specs/lan.md#acceptance-scenarios) hold through real service connections. No local capability is reachable by forwarding arbitrary frames.
- [ ] 2.2 Connect remote subscriptions, commands, directory and resource streams to e-client.
  - Dependencies: 1.5, 2.1
  - Acceptance: [Scenarios 2, 3 and 5](specs/lan.md#acceptance-scenarios) work through the network including host policy, delayed messages and queue recovery.
- [ ] 2.3 Integrate local and remote host routing into Desktop, management panels, privacy and resource UI.
  - Dependencies: 2.2
  - Acceptance: Hidden UI and isolated live runs demonstrate [scenarios 2 and 6](specs/lan.md#acceptance-scenarios); local file and draft operations never consume remote content. No network or real history in fixtures.
- [ ] 3.1 Synchronize current contracts and validate the integrated workspace.
  - Dependencies: 2.3
  - Acceptance: Architecture, affected specs and guides match actual behavior. Formatting, Clippy, architecture, Doco and scoped local regression checks recorded.
- [ ] 3.2 Perform independent QA and real two-device LAN acceptance.
  - Dependencies: 3.1
  - Acceptance: Independent s-model review and [all six scenarios](specs/lan.md#acceptance-scenarios) verified with explicit platform and network evidence. Record open issues; do not infer physical LAN results from loopback.

## Verification
- 1.1: `cargo test --offline -p e-client directory::` passed 4 cases including a real bookmark save/restore, wrong server, stale connection and mount incarnations, address tampering and retry budget. `cargo test --locked --offline -p e-runtime --lib session_client::` passed 8 cases including the remote opening frame and draft boundary. `cargo clippy -p e-client --offline --locked --all-targets --no-deps -- -D warnings` passed. With dependencies, strict linting stopped at eight existing e-runtime warnings in requests, agent, duration and link. See the integrated Windows checks below for the final desktop driver.
- 1.2: Windows `cargo test --offline --locked -p e-runtime --features lan --lib lan::` passed 10 tests, including QUIC loopback, TLS suite/group, signature failure on each side, pin rejection, anonymous/downgrade rejection, DPAPI key reopening, guess budget, admission and restart/revocation.
- 1.3: `cargo test --offline --locked -p e-server --features lan --lib shared_session::remote::` passed 11 tests including five service/actor cases for observer and lease behavior, five projection cases and one QUIC mount authorization case.
- 1.4: `cargo test --offline --locked -p e-server --features lan --lib -- host_catalog:: storage::tests::resume_picker_scopes_workspace_before_recent_limit` passed all 5. Host routes use the saved model catalog, not visitor probes.
- 1.5: The Windows resource, history deletion and QUIC link tests passed. Reproduced abandoned upload retention with a stalled second body and missing image replay after source replacement. The link test now checks interactive control while stalled, cleanup of partial and fully staged batches, rejection of the old commit, successful replacement send, sanitized Preview and thumbnail/full retrieval from a prepublished call. An identical history operand without a publication grants no image access.
- 2.1/2.2 (in progress): `shared_session::gateway::tests::management_departure_allows_only_link_continuation_then_idle_exit` passed with the real same-user management endpoint, password and consent on QUIC loopback, UI departure, reconnect, stranger denial and idle shutdown. No physical LAN or discovery evidence yet.
- 2.3 (in progress): Two isolated live desktop drivers on Windows loopback exercised pairing, explicit mount, host UI departure, history observation, takeover, host completion, sanitized Preview, disconnect and offline restart with no local history rows. Hidden `--mock` at 125% DPI: opened the globe at 1500×1000, entered a private address and independent pin, confirmed a masked password at 800×650, dismissed with Escape and verified the same hidden PID. The fixture did not connect to a network.
- 3.1 (in progress): `cargo fmt --all --check`, `git diff --check` and `doco check remote-workspaces` passed. Workspace Clippy completed with warnings; strict e-client Clippy passed. `cargo test --offline --locked -p e-server --test architecture` passed 11/12 including the dependency boundary. The new `shared_session` cycle is gone. `server_production_modules_are_acyclic_and_isolated` reports only the existing Antigravity/Claude/Codex/usage cycle, reproduced with the unchanged test against a clean `git archive 7d01c4c`. Do not relax this check.

## Handoff — Windows integration checkpoint

Continue on **feat/remote-workspaces**, forked from **dev/main** at `7d01c4c`. The integrated branch is authoritative; do not reapply patches from the parallel `remote-*` worktrees. **dev/main** advanced to `3825a3f` by this checkpoint. Check overlap before integrating upstream, especially session and permission policy. This change is active, not ready to complete or archive. Start with `doco context remote-workspaces`, [implementation boundaries](implement.md) and the [six acceptance scenarios](specs/lan.md#acceptance-scenarios).

### Reproduce the checkpoint

Run from the workspace root on Windows. The first command initializes the GPUI submodule on a fresh checkout. These commands used the locked dependency cache; drop `--offline` if it is not populated. Build both binaries together: same-user IPC is now version 44. The development build passed, not a signed release or installer test.

```powershell
git submodule update --init vendor/yummy-gpui
cargo build --offline --locked -p e-agent --bin e-server -p e-desktop --bin e-desktop
cargo test --offline --locked -p e-client --features lan --lib -- directory::
cargo test --offline --locked -p e-runtime --features lan --lib -- lan:: session_client::
cargo test --offline --locked -p e-server --features lan --lib -- shared_session::remote:: shared_session::gateway:: remote_resources:: host_catalog:: storage::tests::project_delete_preflights_every_lease_and_only_removes_exact_workspace_history
cargo test --offline --locked -p e-desktop --bin e-desktop -- live::tests:: remote:: completion::
cargo clippy --offline --locked -p e-client --features lan --all-targets --no-deps -- -D warnings
cargo clippy --workspace --all-targets --offline --locked
```

The four scoped test commands passed 4, 18, 20 and 33 cases respectively. These are separate from the architecture suite above. The tests use disposable state, not installed agents or a second machine.

### Resume in this order

1. **2.1 — admission and host policy.** Exercise host-side unshare/re-share and revocation over real management IPC with live and recovering visitors. Verify old tokens, mounts and resource streams stop working even if the same workspace returns between directory refreshes. Start in [gateway.rs](../../../../../crates/e-server/src/shared_session/gateway.rs), [link.rs](../../../../../crates/e-server/src/shared_session/remote/link.rs) and [admission.rs](../../../../../crates/e-runtime/src/lan/admission.rs).
2. **2.2 — transport races.** In [fleet.rs](../../../../../crates/e-client/src/fleet.rs) and [remote.rs](../../../../../crates/e-desktop/src/live/remote.rs), exercise a lost link during attach/remove, delayed directory replies and restored mounts. Race two visitors against local reclaim before and after the 30-second window. Drop a send or decision after possible delivery; check that the host does not receive a duplicate. Cover interrupted uploads with a real stop or approval in addition to the tested control change.
3. **2.3 — UI and privacy.** Check a live successful image read through [content.rs](../../../../../crates/e-server/src/shared_session/content.rs) to the Desktop gallery and back from saved history. Test late replies after panel replacement, failed send draft retention, search and navigation on loss, collisions across two hosts, and inspect the visitor's entire state directory after exit. Repeat narrow UI checks in English and with reduced motion. Verify host-owned model, permission and workspace choices against real agents.
4. **3.1/3.2 — release gates.** Rerun scoped tests, formatting, workspace Clippy, architecture and Doco after fixes. Arrange the requested independent **s-model QA** on the integrated branch. Separately run all six scenarios on two physical Windows devices on a private LAN, using the [setup guide](../../../../guides/development.md#lan-workspaces-on-windows). Record build revisions, device roles, discovery vs manual entry, observed results and failures without passwords, private keys or continuation tokens. Neither independent QA nor physical LAN acceptance has run; loopback and hidden fixtures cannot substitute for either.
