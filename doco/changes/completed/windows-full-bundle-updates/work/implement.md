# Implementation design

## 1. Baseline and goals

Baseline commit: `a0a133c2` on `master`.

Relevant entry points today:
- Release packaging: [release.py](../../../../../tools/distribution/release.py) already emits signed `latest.json` / `preview.json` with `components.client`, `components.server`, `ipcVersion`, and both `UPDATER_{label}-windows-x64-client.zip` and `UPDATER_{label}-windows-x64-full.zip`.
- Desktop updater: [update.rs](../../../../../crates/e-desktop/src/update.rs), [manifest.rs](../../../../../crates/e-desktop/src/update/manifest.rs), [worker.rs](../../../../../crates/e-desktop/src/update/worker.rs), [files.rs](../../../../../crates/e-desktop/src/update/files.rs), [ui.rs](../../../../../crates/e-desktop/src/update/ui.rs). Currently `Manifest::check_upgrade` rejects any change to `ipc_version`, `components.server.files`, or non-Desktop `components.client.files`; `worker.rs` only stages and swaps `e-desktop.exe`.
- Local IPC & locks: [local_ipc.rs](../../../../../crates/e-runtime/src/local_ipc.rs) and [windows.rs](../../../../../crates/e-runtime/src/local_ipc/windows.rs) own `PROTOCOL_VERSION` (currently 58), `SERVICE_LOCK` (`.e-session-server.lock`), `LAUNCH_LOCK` (`.e-session-launch.lock`), and `Endpoint::{listen, connect, connect_or_launch}`.
- Shared service lifecycle: [shared_session.rs](../../../../../crates/e-server/src/shared_session.rs), [lifecycle.rs](../../../../../crates/e-server/src/shared_session/lifecycle.rs), and [cli.rs](../../../../../crates/e-server/src/cli.rs). `Lifecycle` tracks `attachments` and per-actor `processing` / `idle` / `pi_fence` state; `cli.rs` currently waits only on `ctrl_c` and `stop_when_idle`.
- Local client facade: [local.rs](../../../../../crates/e-client/src/local.rs).
- Desktop startup & menus: [main.rs](../../../../../crates/e-desktop/src/main.rs), [desktop.rs](../../../../../crates/e-desktop/src/desktop.rs), [menus.rs](../../../../../crates/e-desktop/src/ui/menus.rs).
- Offline rehearsal: [update_rehearsal.py](../../../../../tools/windows/update_rehearsal.py).

Design goal: deliver full-bundle updates cleanly along existing crate boundaries without over-engineering or duplicating state across layers. Keep the protocol and worker structure clean so a future recovery-ledger phase (`doco:windows-desktop-updates`) can add interrupt/resume modes without rewriting the transaction or IPC architecture.

## 2. Overall approach

Preserve strict workspace boundaries (`e-runtime` <- `e-client` / `e-server`; `e-desktop` never links `e-server` in production):

1. **`e-runtime`** owns:
   - State-root maintenance lock (`.e-session-maintenance.lock`) and service-lock probing on `Endpoint`.
   - OS peer PID inspection on local IPC connections (`Connection::peer_pid()`).
   - Local-only `ClientMessage` / `ServerMessage` variants for service update inspection and graceful shutdown, with a bumped `PROTOCOL_VERSION`.
2. **`e-server`** owns:
   - Tracking per-attachment local peer PIDs in `Lifecycle` (alongside active actor and LAN link counts).
   - Serving `InspectService` and `ShutdownForUpdate` on local IPC only (never exposed over LAN).
   - Exiting `cli.rs` cleanly when `Lifecycle::stop()` is triggered by an accepted update shutdown, releasing `.e-session-server.lock`.
3. **`e-client`** owns:
   - Thin non-launching `LocalHost::inspect_service` helper over `Endpoint::connect()` so Desktop can query the running service without starting one.
4. **`e-desktop::update`** owns:
   - `manifest.rs`: Classify upgrades into `UpdateKind::ClientOnly` vs `UpdateKind::FullBundle`, compute the changed managed file set, and extract verified files from `client.zip` or `full.zip`.
   - `service.rs` (new focused submodule): Encapsulate Desktop-side `inspect` and worker-side `acquire_maintenance_and_stop` / same-installation executable verification.
   - `worker.rs`: Execute multi-file staging, lockability pre-check, full backup, same-volume atomic replacement, rollback on failure, and best-effort Setup `DisplayVersion` update.
   - `ui.rs` + `main.rs`: Pass the resolved canonical state root into `update::Launch`, query `service::inspect` before confirming a `FullBundle` restart, and verify new `e-server` readiness inside the restarted Desktop before acknowledging `desktop.ready`.

## 3. APIs and data model

### 3.1 `e-runtime::local_ipc`
- Bump `PROTOCOL_VERSION` (58 -> 59).
- Add `MAINTENANCE_LOCK: &str = ".e-session-maintenance.lock"`.
- New `Endpoint` methods:
  - `pub fn lock_maintenance(&self) -> io::Result<fs::File>`: acquires an exclusive non-blocking lock on `MAINTENANCE_LOCK`.
  - `pub fn try_lock_service(&self) -> io::Result<fs::File>`: probes `SERVICE_LOCK` exclusively so the updater can confirm `e-server` has exited and closed its listener without duplicating the lock filename.
- `Endpoint::listen`: checks `try_lock(MAINTENANCE_LOCK)` before binding (drops the probe immediately); returns `WouldBlock` with `"session service is under maintenance"` if held.
- `Endpoint::start` (`connect_or_launch`): before spawning sibling `e-server`, checks `try_lock(MAINTENANCE_LOCK)` (drops probe immediately); if `WouldBlock`, backs off on the existing `START_RETRY` loop until released or `START_TIMEOUT`.
- `Incoming` / `Connection` peer PID:
  - On Windows (`local_ipc/windows.rs`): read `GetNamedPipeClientProcessId` when accepting a named pipe connection; store `Option<u32>` on `Incoming` / `Connection`.
  - On Unix (`local_ipc/unix.rs`): read `peer_cred().ok().and_then(|c| c.pid()).and_then(|p| u32::try_from(p).ok())`.
  - Expose `pub fn peer_pid(&self) -> Option<u32>` on `Connection`.

### 3.2 `e-runtime::shared_session` (local IPC wire types)
Add minimal local-only control messages:
- `ClientMessage`:
  - `InspectService`
  - `ShutdownForUpdate`
- Data structs:
  - `ServiceStatus { pub executable: PathBuf, pub pid: u32, pub active_work: usize, pub other_clients: usize }`
  - `ShutdownReply`: `Accepted` | `Blocked { reason: String }`
- Wire replies (sent directly on the request connection like `ReadPermissionLevel` / `ReadPrompts`, without entering `subscribe`):
  - `InspectService` replies with `ServiceStatus`.
  - `ShutdownForUpdate` replies with `ShutdownReply`.

### 3.3 `e-server::shared_session::lifecycle` & `cli.rs`
- `Lifecycle`:
  - Replace bare `attachments: usize` with a small map/counter tracking local attachments by `Option<u32>` peer PID plus `remote_attachments: usize` (or track each attachment's `Option<u32>` PID in `HashMap<u64, Option<u32>>`, where remote/LAN holds use `None`).
  - `pub(super) fn inspect(&self, requester_pid: Option<u32>) -> (usize, usize)` returning `(active_work, other_clients)`:
    - `active_work`: count of actors where `actor.processing || !actor.idle || actor.fence_changed()`.
    - `other_clients`: count of distinct local attachment PIDs not equal to `requester_pid`, plus any attachment with `pid == None` (remote/unknown).
  - `pub(super) fn try_stop_for_update(&self, requester_pid: Option<u32>) -> Result<(), String>`: under the single `self.state` mutex, checks `active_work == 0` and `other_clients == 0`; if clear, sets `self.stop.send_replace(true)` and returns `Ok(())`; otherwise returns a clear localized/concise reason string without stopping.
  - `pub(super) async fn wait_stopped(&self)`: awaits `self.stop.subscribe()` until `*rx.borrow_and_update()` is `true`.
- `Service::serve`:
  - Handle `ClientMessage::InspectService`: collect `std::env::current_exe()`, `std::process::id()`, and `self.0.lifecycle.inspect(connection.peer_pid())`; reply with `ServiceStatus`.
  - Handle `ClientMessage::ShutdownForUpdate`: call `self.0.lifecycle.try_stop_for_update(connection.peer_pid())`; reply with `ShutdownReply::Accepted` or `ShutdownReply::Blocked { reason }`.
- `cli.rs`:
  - Add `_ = service.wait_stopped() => break Ok(())` to the main `tokio::select!` loop so an accepted update shutdown exits cleanly, flushes handlers/actors, drops `listener` (releasing `SERVICE_LOCK`), and returns `ExitCode::SUCCESS`.
  - Add a minimal fenced probe mode: `e-server --state-dir <path> --update-probe` (for Desktop startup self-checks):
    - Runs normal environment init, `Endpoint::new`, `Endpoint::listen`, `Store::open`, and `Service::new` on the provided disposable state directory.
    - Serves **only** `InspectService` and `ShutdownForUpdate` (rejecting all session/catalog/LAN messages so it can never admit application work).
    - Exits cleanly (returning `ExitCode::SUCCESS` and releasing `SERVICE_LOCK`) on any of: `ShutdownForUpdate`, `stdin` EOF (when the spawning parent exits or crashes), or a bounded self-timeout (e.g. 15s).

### 3.4 `e-desktop::update`
- `manifest.rs`:
  - `pub(super) enum UpdateKind { ClientOnly, FullBundle }`
  - `pub(super) struct UpgradePlan { pub(super) kind: UpdateKind, pub(super) files: Vec<String> }`
    - `files` lists the allowlisted managed relative paths to replace (always includes changed component binaries; includes changed/bundled `licenses/*` files when present in the selected archive).
    - Classification rule in `Manifest::plan_upgrade(&self, current: &Self, running_tag: &str) -> Result<UpgradePlan>`:
      1. Validate baseline identity (`identifies_running`), advancing release ID and version, monotonic component revisions, and revision-vs-content consistency.
      2. Determine `full = self.ipc_version != current.ipc_version || self.components.server.files != current.components.server.files`.
      3. If `!full`: ensure `current.ipc_version == e_runtime::local_ipc::PROTOCOL_VERSION`. Collect changed files in `CLIENT`.
      4. If `full`: collect all changed files across `CLIENT` and `SERVER`.
      5. Require at least one changed binary file; include allowlisted `LICENSES` in the replacement plan for `FullBundle` (or when replacing client bundle).
      6. Validate the required archive (`client.zip` for `ClientOnly`, `full.zip` for `FullBundle`) exists in `self.assets`.
  - `Manifest::archive_for(&self, kind: UpdateKind) -> Result<(String, &Artifact)>`: resolves `UPDATER_{label}-windows-x64-client.zip` or `UPDATER_{label}-windows-x64-full.zip`.
  - `Manifest::extract_plan(&self, kind: UpdateKind, source: &Path, next_dir: &Path, files: &[String]) -> Result<()>`: verifies exact allowlist (`CLIENT + LICENSES` or `CLIENT + SERVER + LICENSES`), verifies SHA-256 of every binary entry in the archive, and writes only the planned `files` into `next_dir` (creating `licenses/` subdir if needed).
- `worker.rs`:
  - Persist a compact `plan.json` in the staging directory: `{ kind, state_dir, files }`.
  - Use the `next` subdirectory for new files and `backup` for backed-up old files. Retain the signed archive payload until the worker has rechecked the staged licenses against it; their digests are covered by the archive rather than listed individually in the manifest.
  - Keep existing `baseline.json/.sig`, `target.json/.sig`, `update-worker.exe`, `vcruntime140.dll`, `skip-open-tabs`, `desktop.ready`, `outcome.txt`.
  - Note on `vcruntime140.dll`: `update-worker.exe` runs from inside the staging directory and already carries its own verified copy of the old `vcruntime140.dll` beside it, so replacing `<install>\vcruntime140.dll` will not conflict with the running worker.

## 4. Algorithms and rules

### 4.1 Pre-restart check in Desktop UI
1. In `main.rs`, initialize the storage environment before `update::Launch::new` and resolve the canonical `state_dir` once via `e_agent_store::offline::resolve_state_root(state.clone())`, passing it into `update::Launch::new`.
2. When the user clicks the ready update button (`State::Ready`):
   - For `ClientOnly`: open `Menu::DesktopUpdate` immediately as today.
   - For `FullBundle`: inspect the local service asynchronously (`service::inspect(&state_dir)` — non-launching, bounded timeout) and refresh the menu state. If a service is running:
     - If its executable path does not match `<install>\e-server.exe` (canonical path comparison), block with a clear explanation (foreign service).
     - If `active_work > 0`, block with the active count ("请等待当前 N 个活跃任务完成或停止后再更新").
     - If `other_clients > 0`, block ("请先关闭其他连接到本地服务的窗口或终端").
3. When the user confirms restart in `Menu::DesktopUpdate`:
   - Re-check local blockers and checkpoint drafts/layout (`checkpoint_update_restart`).
   - Spawn `update-worker.exe` and close the Desktop window (`w.remove_window()`).

### 4.2 Worker execution (`worker::run`)
1. Acquire exclusive `.e-desktop-update.lock` (waiting up to 12s for Desktop to exit and drop its own IPC connections).
2. Verify the baseline and target manifests against the embedded trust anchor, then recompute `plan_upgrade` and compare it with the staged plan. A successful stage can identify a later installed baseline even if the running Desktop build's embedded tag did not change. Use its signed target only if its build and IPC match the running client and every installed binary matches the target; a success marker alone is not proof.
3. If `FullBundle`:
   - Acquire `Endpoint::new(&plan.state_dir)?.lock_maintenance()` (held until replacement completes or rolls back).
   - Attempt non-launching `Endpoint::connect()`:
     - If no service is running (`NotFound` / `ConnectionRefused`): proceed (the maintenance lock prevents any new launch).
     - If connected: send `InspectService`, confirm `executable` matches `<install>\e-server.exe`; send `ShutdownForUpdate`. If `Blocked { reason }`, drop maintenance lock, write `outcome.txt`, restart old Desktop, and exit without modifying any file.
     - On `Accepted`: drop IPC connection and poll `endpoint.try_lock_service()` (up to 10s, 100ms interval) until `SERVICE_LOCK` is free, confirming `e-server.exe` has exited. If it times out, abort without touching any files and restart old Desktop.
4. Verify baseline installed hashes (`old.check_installed(install)`), worker/CRT hashes, and staged `next/<rel>` hashes.
5. **Lockability pre-check**: for every target `<install>/<rel>` in `plan.files` that already exists, open it with `read(true).write(true).share_mode(0)` and drop immediately. If any file (e.g., `e.exe` in a user terminal) is in use, abort before mutating anything, report the locked filename in `outcome.txt`, release locks, and restart old Desktop.
6. **Backup & atomic swap**:
   - Copy every existing target file into `stage/backup/<rel>` (verifying baseline digest for binaries).
   - Iterate `plan.files`: call `files::replace(&stage/next/<rel>, &install/<rel>)`, recording each swapped path in `swapped: Vec<String>`.
   - If any `files::replace` fails: roll back every path in `swapped` in reverse order from `stage/backup/<rel>` (verifying backup digest for binaries), write error to `outcome.txt`, release locks, and restart old Desktop.
7. Release `.e-desktop-update.lock`, **while keeping the canonical `.e-session-maintenance.lock` held** for `FullBundle` updates until startup is confirmed (or rollback finishes). Because the canonical maintenance lock remains held, neither other clients nor the restarted Desktop's `live` driver can launch or attach to a canonical candidate `e-server.exe` before startup is verified.
8. Spawn restarted `<install>\e-desktop.exe --desktop-update-restart <stage> ...` and wait up to 25s for `desktop.ready`:
   - Inside restarted Desktop (`main.rs` / `update::Launch::new` / `update::acknowledge`):
     - Verify the signed target identity on restart. If the target reuses Desktop unchanged, check the running executable against the unchanged signed digest rather than requiring it to carry a new embedded release tag.
     - If `outcome.is_none()` and `plan.json` is `FullBundle`: before launching `live::start` or opening the window, run a fenced candidate service probe on a fresh (not pre-created) disposable subdirectory inside `stage` (e.g., `stage/probe-state`, letting `Endpoint::new` create it with the required private ACL):
       1. Spawn `<install>\e-server.exe --state-dir <probe_dir> --update-probe` with piped `stdin` (keep the `ChildStdin` open for the duration of the probe).
       2. Connect via `Endpoint::connect()` (bounded retry/timeout, never `connect_or_launch`), send `InspectService`, and verify `executable` resolves to `<install>\e-server.exe` on the new `PROTOCOL_VERSION`.
       3. Send `ShutdownForUpdate`, verify `Accepted`, drop `stdin`, await `child.wait()` (confirming clean exit and unlocked `<install>\e-server.exe`), and remove `probe_dir`.
       4. If any probe step fails, exit Desktop with a non-zero error so the worker triggers rollback.
     - Open the Desktop window; on the first frame, `update::acknowledge` writes `desktop.ready`.
   - In worker:
     - If `desktop.ready` appears: write success to `outcome.txt`, **release the canonical `.e-session-maintenance.lock`** (allowing Desktop's live driver to launch the new canonical service), remove the backup, and best-effort refresh Inno Setup HKCU `DisplayVersion` if `InstallLocation` matches the installation.
     - If child exits before `desktop.ready`: canonical `e-server.exe` was never started (maintenance lock stayed held), and any probe `e-server` exits automatically on `stdin` EOF. Re-acquire `.e-desktop-update.lock`, wait briefly (up to 2s) if needed for target file lockability to clear after probe exit, verify backup hashes, restore all `plan.files` from `stage/backup/<rel>`, release maintenance & desktop locks, write rollback outcome, and restart old Desktop.
     - If child times out while still running: never kill it; release the maintenance lock only after leaving the backup and diagnostic in `outcome.txt` (same safe rule as today).

### 4.3 Protocol compatibility note
`update-worker.exe` is a copy of the **old** `e-desktop.exe`, so it speaks the **old** `PROTOCOL_VERSION` to shut down the **old** `e-server.exe`. Because the worker keeps the canonical `.e-session-maintenance.lock` held until `desktop.ready` is confirmed, no new-version canonical `e-server.exe` is ever started before confirmation, and the disposable `--update-probe` child started by the **new** `e-desktop.exe` (speaking the **new** `PROTOCOL_VERSION`) automatically exits cleanly on `ShutdownForUpdate` or parent `stdin` EOF. Therefore, rollback across an IPC `PROTOCOL_VERSION` bump never requires cross-version IPC and never force-kills a process.

## 5. Fixed decisions and discretion

Fixed decisions:
- Reuse existing `e-desktop.exe --desktop-update-worker` architecture; do not introduce a separate `e-updater.exe` binary.
- Use OS peer PID (`GetNamedPipeClientProcessId` / `peer_cred`) on local IPC rather than client-declared IDs.
- Never force-kill `e-server.exe`, `e.exe`, or `e-desktop.exe`.
- Keep the canonical `.e-session-maintenance.lock` held by the worker through `FullBundle` startup verification; validate the candidate `e-server.exe` via a disposable `--update-probe` process bound to parent `stdin` EOF so rollback works cleanly even across IPC `PROTOCOL_VERSION` bumps.
- Block `FullBundle` updates when active work or other clients are present (Phase 1); leave interrupt-and-auto-resume recovery ledger to a separate follow-up.
- Keep code lean and avoid speculative abstractions or redundant fallback paths.

Local discretion:
- Exact helper function names, error wording, UI notice phrasing (matching existing zh-CN / en-US style in `ui.rs`), and internal test helpers.
- Whether `licenses/` files are only replaced when bytes differ or always replaced on update (either is fine as long as backup/rollback covers every replaced file).

## 6. Verification and documentation impact

Verification:
- Scoped unit & integration tests:
  - `e-runtime`: maintenance lock blocks `Endpoint::listen` and stalls/blocks `connect_or_launch` until released; `peer_pid()` returns the client PID on Windows.
  - `e-server`: `InspectService` accurately reports `executable`, `active_work`, and `other_clients` (excluding requester PID); `ShutdownForUpdate` blocks on active work or another client, and cleanly stops the service & releases `SERVICE_LOCK` when idle and sole client.
  - `e-desktop`: `Manifest::plan_upgrade` classification (`ClientOnly` vs `FullBundle`, skipped versions, downgrades, companion-only changes), multi-file `extract_plan`, multi-file swap + locked-file pre-check abort + mid-swap rollback + startup-failure rollback.
- Update [update_rehearsal.py](../../../../../tools/windows/update_rehearsal.py) (e.g. `--full` mode) so full-bundle local rehearsal builds and signs `UPDATER_*-full.zip` with distinct server/client binaries and verifies end-to-end replacement.
- Run workspace formatting check (`cargo fmt --check`) and scoped `cargo clippy` on touched crates (`e-runtime`, `e-server`, `e-client`, `e-desktop`).

Documentation impact (synchronize on delivery):
- [doco/architecture.md](../../../../../doco/architecture.md): update the Windows Desktop updates paragraph to reflect coordinated full-bundle updates and the state-root maintenance lock.
- [doco/specs/presentation.md](../../../../../doco/specs/presentation.md#windows-desktop-updates): update the Windows Desktop updates contract to describe `ClientOnly` vs `FullBundle` behavior, service blockers, and multi-file rollback.
- [doco/specs/runtime-and-adapters.md](../../../../../doco/specs/runtime-and-adapters.md): document the state-root maintenance lock and local-only `InspectService` / `ShutdownForUpdate` contract.
- Do not modify `README.md`.
