# Execution tasks

- [x] 1.1 Publish actor facts and implement the read-only local and LAN streams.
  - Design: [implementation](implement.md)
  - Acceptance: Coalesced, bounded state; scoped visitor projection and retirement without session or catalog side effects.
- [x] 1.2 Project activity in the headless client and Desktop.
  - Dependencies: 1.1
  - Acceptance: Unopened rows and target cards track work, including reconnect, without taking control or inventing unread results.
- [x] 2.1 Verify workflows and synchronize current contracts.
  - Dependencies: 1.2
  - Acceptance: Record focused tests, composition, formatting, Clippy and Doco results plus any outstanding acceptance limits.

## Verification

- Independent acceptance follow-up: the Windows loopback probe with Alpha waiting for approval returned `ready=true` and `Blocked` immediately after removing Beta in both reruns. Six more remove/add cycles retained Alpha's incarnation and wait through each replacement snapshot (10–22 ms to the next publication after removal). The client regression `switching_mounts_keeps_only_continuous_grants_until_the_snapshot` covers delayed old output, consecutive handoffs, replacement grants, revision changes and transport changes. Scoped direct, proxy, projection and LAN authorization tests passed.

- `cargo test --locked -p e-agent --no-default-features --test codex_native -- workspace-bot` and `shared-children` passed against a separate service process and the native protocol fixture. Checked assigned work before attachment, failure, subsequent manual control without an assignment Stop grant, coordinator and child exclusion, and background-only activity after parent detachment. For `shared-children`, set `GIT_CEILING_DIRECTORIES` to the disposable temporary root so it is not part of the enclosing Git project.
- Scoped `e-server --features lan` tests passed for activity mount authorization, isolation, replacement, reconnect, retirement, zero actor allocation by the reader, assignment authority and stale recovery controls. Scoped `e-runtime --features lan` version and handshake checks passed.
- Scoped `e-client --features lan,direct,local-catalog` tests passed for stale revisions, reordered frames, gaps, direct and proxied visitors, remount and revocation. The proxy test passed six additional consecutive runs after keeping its service alive until the host confirms disconnect.
- `cargo test --locked -p e-desktop --bin e-desktop unopened_session_activity -- --ignored --nocapture` passed on Windows with a disposable `EAGENT_CONFIG_DIR` containing `permissions.level = 'manual'` and Python 3 on PATH. Two offscreen GPUI desktops used local IPC and an admitted loopback visitor with a third session owner and a Pi JSONL fixture. Both discovered the session unopened, showed a wait, advanced the work clock, and returned to idle without unread on interruption. Opening and closing the observer and remounting the visitor retained the clock. Four existing Desktop tests covering unread, hidden Bots, drafts and read time passed. No hosted inference or visible window was used.
- The Desktop and iOS mobile production dependency graphs passed the [client composition checks](../../../../../tools/acceptance/client-composition.mjs). `cargo check --locked -p e-client --no-default-features --features direct` and the separate `local-catalog` build passed on Windows. The iOS simulator build could not run here: the `aarch64-apple-ios-sim` Rust target is not installed.
- `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -j 10` and `doco check session-activity-stream` passed. Clippy reported existing warnings outside the changes.
- The unrelated `admitted_streams_cannot_bypass_mount_or_directory_membership` test fails on both this branch and an isolated export of 49837b18: the queue projects the attachment submission's slash command instead of remaining empty. The original assertion and attachment behavior are unchanged.
