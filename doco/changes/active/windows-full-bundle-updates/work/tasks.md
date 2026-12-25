# Execution tasks

- [x] 1.1 Add maintenance lock, peer PID, and service update IPC in `e-runtime`, `e-server`, and `e-client`
  - Design: [implementation](implement.md) (§3.1–3.3)
  - Acceptance: `Endpoint::lock_maintenance` blocks `listen` and fences `connect_or_launch`; `Connection::peer_pid` reports the local client PID; `e-server` serves local-only `InspectService` and `ShutdownForUpdate`, rejecting active work or other clients and exiting cleanly (releasing `SERVICE_LOCK`) when idle; `LocalHost::inspect_service` queries without spawning `e-server`; scoped tests in `e-runtime` and `e-server` pass.

- [ ] 1.2 Generalize `e-desktop` update manifest, service coordination, fenced `--update-probe` startup check, and multi-file transactional worker
  - Dependencies: 1.1
  - Blocked: none
  - Design: [implementation](implement.md) (§3.3–3.4, §4.1–4.3)
  - Acceptance: `e-server --state-dir <path> --update-probe` serves only `InspectService` / `ShutdownForUpdate` and exits cleanly on `ShutdownForUpdate`, `stdin` EOF, or bounded timeout; `Manifest::plan_upgrade` classifies `ClientOnly` vs `FullBundle` (including companion/server/IPC changes) and extracts verified planned files from `client.zip` or `full.zip`; `update/service.rs` coordinates inspection, same-install check, maintenance lock, graceful shutdown, and fenced disposable-root candidate verification; `worker.rs` keeps canonical maintenance lock held until `desktop.ready`, performs lockability pre-check, full backup, atomic multi-file swap, complete rollback on swap or startup failure (including crash after probe binds and across IPC versions), and best-effort Inno Setup `DisplayVersion` refresh; scoped `e-server` / `e-agent` and `e-desktop` tests cover probe EOF exit, classification, pre-check abort, and rollback.

- [ ] 1.3 Wire Desktop startup state root, update confirmation UI, and local rehearsal support
  - Dependencies: 1.2
  - Blocked: none
  - Design: [implementation](implement.md) (§4.1, §6)
  - Acceptance: `main.rs` passes resolved state root into `update::Launch`; `Menu::DesktopUpdate` indicates full-bundle service restart and surfaces live service blockers before closing Desktop; `tools/windows/update_rehearsal.py` supports full-bundle local rehearsal without breaking client-only rehearsal.

- [ ] 2.1 Run verification and synchronize current Doco contracts
  - Dependencies: 1.3
  - Blocked: none
  - Design: [implementation](implement.md) (§6)
  - Acceptance: Scoped tests pass across `e-runtime`, `e-server`, `e-client`, `e-agent`, and `e-desktop`; `cargo fmt --check` and scoped Clippy pass without new warnings; `doco/architecture.md`, `doco/specs/presentation.md`, and `doco/specs/runtime-and-adapters.md` reflect the delivered behavior; `doco check windows-full-bundle-updates` passes; verification evidence is recorded below.

## Verification

### Windows x64: IPC foundation and regression checks

| Command | Result |
| --- | --- |
| `cargo test --locked -p e-runtime --lib local_ipc` | 7 passed; exercises OS PID, maintenance fence and strict versioning. |
| `cargo test --locked -p e-server --lib shared_session::remote::tests` | 6 passed. |
| `cargo test --locked -p e-server --features lan --lib shared_session::remote::tests` | 6 passed; verifies work and client blockers, including an admitted remote hold. |
| `cargo test --locked -p e-client --features local-catalog --lib local::tests::inspect_service_does_not_launch_for_an_offline_state_root` | 1 passed. |
| `cargo test --locked -p e-agent --no-default-features --test update_shutdown` | 1 passed; real `e-server` acknowledged, exited successfully and released its lock. |
| `cargo test --locked -p e-desktop --bin e-desktop shared_history_takeover_and_rejection_without_native_activation` | 1 passed; existing local IPC regression check. The `update::manifest` filter matched no tests and is not update evidence. |
| `cargo test --locked -p e-server --test architecture workspace_has_two_cli_bins_a_native_desktop_and_downward_production_dependencies` | 1 passed. |
| `node tools/acceptance/client-composition.mjs desktop --target x86_64-pc-windows-msvc --graph-only` | Passed; no production `e-server` edge. |
| `node tools/acceptance/client-composition.mjs mobile --package e-client --no-default-features --features direct --graph-only` | Passed; no local IPC on the direct visitor. |
| `cargo fmt --all --check`; `git diff --check` | Passed. |
| `cargo clippy --locked -p e-runtime -p e-server -p e-client --all-targets --features e-server/lan,e-client/local-catalog` | Passed; existing warnings outside changed code. |
| `cargo clippy --locked -p e-desktop --bin e-desktop`; `cargo clippy --locked -p e-agent --no-default-features --test update_shutdown` | Passed; existing dependency warnings. |
| `python -m py_compile tools/windows/update_rehearsal.py`; `python -m unittest tools.distribution.test_release` | Syntax passed; 8 distribution tests passed. No full-bundle rehearsal was run. |

The maintenance lock uses a shared startup guard held through the spawn or bind operation and an exclusive maintenance guard, so there is no gap between checking the fence and acting. The service freezes admission under the lifecycle mutex before replying, then signals shutdown so its own exit cannot cancel the reply.

### Cross-platform and completion limits

- `cargo check --locked --target x86_64-unknown-linux-gnu -p e-runtime -p e-client` passed. `cargo check --locked --target x86_64-unknown-linux-gnu -p e-server` could not build bundled SQLite without `x86_64-linux-gnu-gcc`. No Unix runtime tests ran.
- Current architecture and specs record the delivered IPC contract and the existing manual Desktop upgrade requirement for IPC changes. They do not claim that the updater uses the new commands.
- `doco check windows-full-bundle-updates` exited 0 with unfinished-task, blocker and path-reference warnings. Do not complete the change while the rollback decision and its dependent acceptance remain open.
