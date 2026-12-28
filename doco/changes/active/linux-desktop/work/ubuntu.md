# Ubuntu x64 native run

Partial evidence for [tasks 1.3 and 2.1–2.4](tasks.md). Ubuntu 24.04.5 GNOME Wayland, 1280 × 800, Rust/Cargo 1.97.1, four vCPUs, 5 GiB RAM and 3 GiB swap. The VM has no hardware graphics acceleration. `vulkaninfo --summary` listed only Mesa 25.2.8 llvmpipe (LLVM 20.1.2, CPU, Vulkan 1.4.318). Desktop loaded the Wayland client and Vulkan libraries and ran llvmpipe threads with `DISPLAY` unset. EGL/Zink device-selection warnings did not prevent presentation.

## Reproduce

Use the VM owner's safe start/stop procedure and one caller. Run commands as `ubuntu` through `vm.py desktop` for graphical checks. The guest `~/linux-desktop` is a source-only snapshot of the branch with local changes and the pinned submodule, not a Git checkout or a packaging tree. `~/e-evidence/source.tar.gz` is the **initial** snapshot, not the final tree. SHA-256 `b5ed150d47d564073e7b8a66683a5ff7380edb6c885cb907715998d7c0b35d15`. Later files were checked individually against the working tree with LF endings (`delta.txt`). Refresh from reviewed sources before using a newer revision. Do not overlay new snapshots on top of old trees.

```sh
cd ~/linux-desktop
source ~/e-evidence/build.env
cargo build --locked -p e-desktop --bin e-desktop
cargo build --locked -p e-agent --bins --features lan
umask 077
export CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=1
cargo test --locked -p e-desktop --bin e-desktop pty::
cargo test --locked -p e-desktop --bin e-desktop voice::downloads::tests
cargo test --locked -p e-client --features local-catalog,lan --lib local::tests
cargo test --locked -p e-server --features lan --lib host_catalog::tests
cargo test --locked -p e-server --features lan --test dsh_acp
cargo test --locked -p e-agent --features lan --test pi_shared -- checkpoints
```

`build.env` selects `~/e-cargo`, three build jobs, no dev/test debug info or incremental outputs, and `RUSTFLAGS=-Clink-arg=-fuse-ld=lld`. First Debug Desktop build: 4m18s. All three ELF executables are under `~/e-cargo/debug`, no unresolved `ldd` libraries. Keep `~/e-cargo` (8.7 GiB) and `~/.cargo` (918 MiB); about 29 GiB free. Release builds need a separate profile. `~/e-evidence/verify.sh` lists additional scoped tests; inspect individual logs and test counts, not just the script exit status.

Run `bash ~/e-evidence/launch.sh live e-replay` for the retained synthetic workspace, or use `demo` instead of `live` for `--mock`. Use a unique user unit name per launch. The launch script isolates HOME, config, state and cwd, uses `/usr/bin:/bin`, and sets two llvmpipe threads. The live route is a local Pi JSONL fixture, not a provider. The guest copy of `crates/e-client/tests/fixtures/pi.py` also supplies fixture/sample defaults for Bot launches without explicit model flags. No application code substitutes a provider. Do not connect the test to personal accounts.

## Observations

Guest evidence: `~/e-evidence`. Host copies under the Linux worktree's ignored `target/linux-vm/` were SHA-256 checked on transfer. `platform.txt`, `live-renderer.txt`, `native-summary.txt`, `recheck.log` and `delta.txt` cover the environment and checks. The VM clock is not a release timestamp.

- `wayland-restore.png` reproduced the oversized restored frame. `resize-after.png` shows the corrected small-display fit, complete Preview controls and key hints after edge resize. Also checked title double-click, maximize/restore and settings. `x11-input.png` is XWayland only: the X11 backend opened with both Wayland variables absent; copied text was readable by `wl-paste`.
- `wayland-clipboard.png` shows typed ASCII, pasted mixed Chinese/English and a PNG. `live-picker.png` and `live-attachment.png` cover the GNOME picker and hover preview. `composer-drop.png` shows the same `附件 sample.png` dropped from a GTK `text/uri-list` source onto the composer. Clipboard text is **not** IME composition.
- `live-prompt.png`, `pi-preview.png`, `wayland-layout.png`: onboarding, discovery, sibling service launch, one-time approval, Preview, interruption and restored history. `bot-confirmed.png` and `bot-interrupted.png`: project Bot persisted across restarts, rejected and allowed reads reached the fixture, and interruption sent abort. `cli-interactive.png` and `cli-tab.png`: run `e --state-dir /home/ubuntu/e-evidence/live/state resume` to select the synthetic ID, resume that ID in the dock PTY, then F12 transfers control from Desktop to CLI. The CLI and Desktop shared one service. Closing the final window left no test workers.
- `wayland-final.png`, `confirm-close.png`, `close-result.txt`: verified project cwd, Ctrl+C, and closing a busy terminal after a large paste. The original blocked-write test timed out even after SIGKILL ended both groups. Nonblocking Linux master I/O with a close wakeup passed both PTY tests and five repeat runs. The running foreground process and terminal threads disappeared on confirmed UI close.
- Passed local catalog, Bot assignment/reconnect, workspace privacy, Unix identity and PATH, LAN service, direct/proxy loopback sessions, DSH ACP service fixture, Pi queue/interrupt/controls/callback delegation/checkpoints and speech download/helper checks. These cover synthetic protocols and local resources only.

## Optimized package run (2.6, partial)

Separate fresh tree `~/pkg-linux`, same VM, branch base `bd3dd981` plus uncommitted port and distribution changes. The 1,015-file LF snapshot included the new updater and pinned GPUI sources, not `.git`, Cargo configuration, credentials, personal data or build outputs. The upload SHA-256 was `e06dc68e6ace5dea8f5b38d43a424bb348f6a08ba956dd4077d44d81c3b7d9f0`. The only subsequent input change was `tools/distribution/linux.py` (SHA-256 `095ce4271316216faedbff0c295acb79350df93721f923304dac09c46cc7d453`); see `~/e-evidence/packages/packaging-delta.sha256`. The earlier tree and cache were retained.

```sh
cd ~/pkg-linux
source ~/e-evidence/build.env
python3 -I tools/package.py --variant preview
python3 -I tools/package.py --variant release
```

Both are optimized **local** 0.5.0 builds. Preview reported `device-entry`, Release no capabilities. Both reported disabled channels and null tag, trust and fingerprint. No publication inputs or credentials. The [native updater tests](update-validation.md) used disposable state. All nine distribution tests passed in Ubuntu. The VM received packaging prerequisites and APT resolved `xdg-utils`; it had about 22 GiB free on handoff.

APT initially counted only dependency space. The DEB step now declares installed KiB and retains versioned ELF dependencies without duplicating runtime names. Repacked both DEBs from the verified payload with the corrected step, repeated inventory, binary, helper and startup checks, and compared again to the original images. APT reported 244 MB for Preview and 233 MB for Release. The loader diversion warning on merged `/usr` did not prevent dependency resolution. Do not use the earlier DEBs.

- Renamed each AppImage into a directory and filename with spaces, checked both command dispatchers and the disposable service probe, launched the real Wayland client, verified the canonical executable and AppImage environment, read-only FUSE mount ID, companion paths and five executable digests. Preview opened Devices and launched the service in the same mount. It survived Desktop exit briefly, then quit on idle and the mount disappeared. Release rendered without the device entry. This is not update/restart acknowledgement.
- Installed each final DEB with APT without recommendations. Launched the registered desktop file via GIO, checked its name, icon, binary paths, `dpkg -V`, matching CLI, sibling launch and helper startup. Preview reinstallation preserved the private test data. APT refused simultaneous channel installation with removals prohibited. Purged each package, checked all commands, application and icon paths absent and rehashed the isolated configuration, layout and history unchanged. No package or mount left active.
- Both RPMs passed digest, dependency, inventory and extraction checks on Ubuntu, **not** an RPM installation. AppImage, DEB and RPM carried identical executables within each variant, and both standalone CLI executables matched. Both CPU helpers resolved their system libraries, matched the embedded SHA-256 pins and rejected launch without a model. No microphone, model inference, cloud service or keyring acceptance.

Evidence: guest `~/e-evidence/packages/`; host ignored `target/linux-qa/` logs and `target/linux-vm/package-*.png` screenshots. Only `target/linux-x64-local/` is intended for the other distribution testers. Its `preview` and `release` directories each contain four downloads and `SHA256SUMS`. The SHA-256 of the checksum file itself is `e1c038bfcd2cb9698ef4c8c9ce721c034d2a3dcd9becaf7f41cc544b69426b93` for Preview and `f36163e6eab7bec5549fdd2ea8e4ac4b29d3b334ff55f8e877bc1da6e08e92c2` for Release. All eight files passed independent guest and host verification. These binaries require **glibc 2.39** and **GLIBCXX_3.4.30**; they do not validate the Ubuntu 22.04 CI baseline. Neither checksums nor RPM digests establish publisher trust.

## Open gates

`cargo test --locked -p e-agent --features lan --test pi_shared -- parity` stops on DSH child cancellation. The retained task outcome was `Uncertain / Unreconciled / Native process cleanup unconfirmed`. The dedicated DSH ACP suite expects Unix to withhold confirmed cancellation and prevent redispatch in this scenario; parity expects a cancelled callback. Reconcile the scenario with the [runtime contract](../../../../specs/runtime-and-adapters.md) before claiming parity. Do not bypass process ownership or settlement checks.

Still needed: native X11, Chinese IME preedit/commit/cancel (no IME installed), scale and multi-monitor behavior, further clipboard and window checks, real authorized agents and Bot assignment delivery, Secret Service (no keyring daemon installed), microphone and recognition with real models, two physical devices, RPM installation, CI baseline, packaged update integration and Windows/macOS runtime regression. See [Linux checks](../../../../guides/testing.md#linux-x64-checks).
