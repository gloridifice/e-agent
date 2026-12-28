# Linux Desktop update validation (2.5, partial)

See the [handoff criteria](specs/update.md), [package metadata](../../../../specs/configuration-and-storage.md#linux-distribution-and-update-metadata) and [Desktop behavior](../../../../specs/presentation.md#linux-desktop-updates). No publication, production keys or live update feeds were used.

## Windows host, offline

From the feature worktree, use the existing Git Bash `source target/linux-check/env.sh` cross environment. Run Cargo with `--locked --offline`. The targets below use the worktree-local cache, not the main checkout.

- `cargo test --locked --offline --target x86_64-pc-windows-msvc -p e-desktop --bin e-desktop update::` — 11 passed, one existing Windows real-sibling probe test ignored. This executes the Linux manifest tests on the host with disposable in-memory Ed25519 keys. It covers raw-key fingerprints, wrong keys and channels, altered JSON and signatures, invalid or duplicate assets, wrong tag/notes/target, payload truncation, excess and hash mismatch, Stable advancement, Preview ordering, replay and IPC changes. It also exercises Windows manifest and transaction regressions and offline Preview discovery.
- `cargo check --locked --offline --target x86_64-unknown-linux-gnu -p e-desktop --release --bin e-desktop` — passed for Stable and again with `--features preview` for Preview, each with a different generated test SPKI and matching channel. Preview tag `preview-20260201.10`. These are type checks, **not** linked binaries or executed build-info checks.
- `cargo test --locked --offline --target x86_64-pc-windows-msvc -p e-server --lib update_shutdown_checks_work_and_peers_on_local_ipc` — passed against disposable local state. Active work and other clients block shutdown; an idle service accepts it.
- Linux default `--tests` check and Preview `cargo clippy --locked --offline --target x86_64-unknown-linux-gnu -p e-desktop --all-targets --features preview --no-deps` passed. One unrelated redundant closure warning in shortcut tests. Windows x64 Preview check and the macOS arm64 Desktop composition graph passed. No macOS build or runtime check.

## Desktop follow-up (2.5, Windows host only)

- GPUI 0.3.14 runs `on_next_frame` before `present()` and exposes no common presentation result on Wayland and X11. The approved [previous-version policy](#previous-appimage-25-windows-host-only) replaces the Linux frame gate. Windows retains its existing receipt.
- The old AppImage path dropped the launch lock after GPUI exit, then tried to lock the directory and image in the worker. Service inspection cannot detect a different state root. Desktop now reserves both before checkpoint and handoff, keeps the menu and download on conflict and restores shared ownership on cancellation. The directory serializes competing conversions, including restoration after a failed exclusive attempt. The worker receives the held reservation.
- The old DEB/RPM completion discarded the path immediately after `reveal_path`. GPUI's Linux reveal is detached and returns no portal result. The saved path now comes from the verified final rename and remains in the update menu independently of that request.
- Repeated the offline Windows `update::` command above with `-- --test-threads=1`: 13 passed, one existing sibling probe ignored. The new tests use independent file handles with a temporary gate file and a GPUI test window with an in-memory clipboard. They cover conflicting attempts, cancellation, exclusive handoff, and Escape, reopen and Enter to copy a path containing spaces and Chinese characters without a file manager. These do not execute Linux directory `flock`, the portal or a real display. Linux `cargo check` with the same locked offline target and package passed for `--tests`, `--release --bin e-desktop` and `--release --bin e-desktop --features preview` with publication inputs unset. Preview Clippy passed with the existing shortcut-test warning. Linux-only conflict, disconnected handoff and package filesystem tests were type-checked, not run.
- Native acceptance still needs Wayland and native X11 first-present failure, retry, exit and timeout with backup inspection; simultaneous confirmations from two state roots on one outer image, late launch, failed checkpoint and retry after the peer closes; and installed DEB/RPM save with portal denial, cancellation and unavailable file manager. Check both languages, long paths, home fallback, clipboard bytes against the actual file, and no installer or privilege prompt. No guest was used in this follow-up.

## Previous AppImage (2.5, Windows host only)

`desktop-started` acknowledges the verified replacement process, disposable sibling probe and main-window creation. It does not assert successful rendering. A legacy frame receipt cannot authorize rotation. The worker releases service maintenance once it has made the startup decision, except that a definite launch failure or exit keeps the fence through safe rollback. An ambiguous live replacement retains both generations and a diagnostic. A normal upgrade publishes the intact original and signed evidence with a no-replace rename and syncs the parent. It rechecks the public recovery path before retiring an authenticated, idle predecessor. There is no startup cleanup.

- Repeated the locked offline Windows `update::` command above with `-- --test-threads=1`: **14 passed, 1 existing sibling probe ignored**. The new host test authenticates both releases, rejects replay, reversed order, wrong installed tag and tampering, and permits an older version and IPC in the recovery image.
- Linux x64 `cargo check --tests`, Preview `cargo clippy --all-targets --features preview --no-deps` and both optimized Desktop checks above passed offline. Each channel used a fresh throwaway Ed25519 public key. One pre-existing shortcut-test Clippy warning. Windows Preview Desktop type-check passed. No guest, Linux link, native execution or production feed was used. Earlier Ubuntu evidence below predates this change.

Rollback follow-up: exchanging B out and back can change its `ctime` without changing its inode or bytes. The worker checks A's recovery binding against B's **pre-exchange** identity and authenticates the release pair before exchanging only `retained.json` for a binding to the verified, restored B. The prior binding stays in the failed stage. Ordinary verification and retirement still require exact stamps. The Linux regression tests below were cross-checked on Windows, not executed natively.

### Native retest

Use the private shell setup below. Run `cargo test --locked --offline -p e-desktop --bin e-desktop update:: -- --test-threads=1` without the ignored probe first. Require the Linux worker tests for two successive upgrades, offline inspection after reopening, cancellation, failed handoff, live invalid receipt, interrupted publication, previous-image contention, modified evidence, extra files, unsafe rollback and a restored original. These use synthetic signatures and executable shell fixtures, not a display or a mounted release. The live candidate waits on a private FIFO. Do not run as root or on a `noexec` temporary filesystem.

For the rollback boundary, run `cargo test --locked --offline -p e-desktop --bin e-desktop update::linux::worker::tests::rollback_ -- --test-threads=1` and require both tests to run. On a mounted rehearsal, install A → B, force C to exit before acknowledgement, then run `--verify-previous-appimage` from the restored B in a fresh process. It must identify the original A. Retry the same C successfully, verify B from C, and check that A's clean slot was retired. An already stale binding must not be repaired or pruned.

For mounted acceptance, use three authenticated test releases A, B and C from one test channel in an isolated offline rehearsal. Keep another installation in the same parent. Use both native display systems, distinct state roots and a pathname with spaces. No production endpoint or user account is a test fixture.

1. Record the outer file inode, mode and SHA-256 before each upgrade. After A → B, run [offline verification and recovery](../../../../guides/development.md#recover-a-linux-appimage) without a display for the verification step. Check A's original inode and bytes, exact signed files and private directory. Start the verified copy on separate state. Confirm that no existing data, sibling installation or original launcher was replaced.
2. Reopen B, reboot, repeat discovery, cancel a staged transfer and dismiss the update menu. Verify the same A after every step. After B → C, confirm the visible slot now holds B, A's clean slot is gone and no unrelated file changed. Repeat with an extra file or damaged signature in A's slot; both slots must survive with a diagnostic.
3. Interrupt a disposable update around exchange and publication. Inspect both outer and stage hashes and signed metadata before and after relaunch. No automatic pruning. Check startup failure before handoff, a live child that never acknowledges, a black window after acknowledgement and a competing user of the replacement. Only a definite failure with both image and service guards available may roll back. Verify service availability without waiting for user input.

## Ubuntu 24.04.5 VM, non-root x86_64 GNU/Linux

The refreshed `~/pkg-linux` snapshot passed all 10 Desktop update tests with `--include-ignored` and the service shutdown test below. The probe launched the matching Debug `e-server` on disposable state. The separate `bundled_helper_rejects_missing_or_replaced_executable` test also passed. Logs: `~/e-evidence/packages/update-tests.log` and `helper-test.log`. These are not signed package or live update runs.

To reproduce, use an isolated desktop account, an executable local filesystem with `RENAME_EXCHANGE`, the [native toolchain](../../../../guides/development.md#linux-x64-development) and cached dependencies. Do not use personal state, config or agent accounts. Keep outbound update access disabled. The test suite uses synthetic signed releases and temporary files. The ignored probe runs a real sibling on disposable state.

```sh
set -eu
umask 077
sandbox=$(mktemp -d)
export EAGENT_CONFIG_DIR="$sandbox/config" TMPDIR="$sandbox/tmp"
mkdir -m 700 "$EAGENT_CONFIG_DIR" "$TMPDIR"
unset E_DESKTOP_PUBLIC_KEY E_DESKTOP_UPDATE_CHANNEL E_DESKTOP_PREVIEW_TAG
unset E_DESKTOP_REHEARSAL_PUBLIC_KEY E_DESKTOP_REHEARSAL_TAG
cargo build --locked --offline -p e-agent --bin e-server
cargo test --locked --offline -p e-desktop --bin e-desktop update:: -- --include-ignored --test-threads=1
cargo test --locked --offline -p e-server --lib update_shutdown_checks_work_and_peers_on_local_ipc
```

Require nonzero matching test counts. Check refusal of linked, extracted and changed files, competing maintenance, DEB/RPM handoff, failed startup with the original restored, unsafe rollback with backup retained, disposable sibling probe, and rejection of busy work or other clients. The failure fixtures are small scripts, not mounted AppImages.

For build identity only, in the same shell generate **fresh** public keys. The private keys pass directly to OpenSSL and are discarded. Do not launch these builds against a real release feed.

```sh
for channel in stable preview; do
  openssl genpkey -algorithm ED25519 | openssl pkey -pubout -outform DER > "$sandbox/$channel.der"
  export E_DESKTOP_UPDATE_CHANNEL="$channel"
  E_DESKTOP_PUBLIC_KEY=$(openssl base64 -A -in "$sandbox/$channel.der")
  export E_DESKTOP_PUBLIC_KEY
  set --
  unset E_DESKTOP_PREVIEW_TAG
  if [ "$channel" = preview ]; then
    export E_DESKTOP_PREVIEW_TAG=preview-20260201.10
    set -- --features preview
  fi
  cargo build --locked --offline --release -p e-desktop --bin e-desktop "$@"
  tail -c 32 "$sandbox/$channel.der" | sha256sum
  "${CARGO_TARGET_DIR:-target}/release/e-desktop" --build-info
done
unset E_DESKTOP_UPDATE_CHANNEL E_DESKTOP_PUBLIC_KEY E_DESKTOP_PREVIEW_TAG
```

Compare the digest with `updateKeySha256`, both channel fields with the selected channel, and `previewTag` and `capabilities` with the package contract. Rebuild without publication inputs and check null trust, key and tag.

## Still required before acceptance

- Test real [installed packages](../../../../guides/testing.md#linux-package-checks) and both display systems. Use offline, isolated signed artifacts with test keys only. Linux has no runtime feed override. A controlled test transport for complete discovery-to-UI rehearsal is still needed; do not point test clients at production or relax host validation.
- Check the pinned runtime's read-only FUSE mount, mount ID availability, renamed outer path with spaces, stale environment removal, mount lifetime after GPUI shutdown, inherited socket across AppRun, process acknowledgement and service continuity after the maintenance fence. Repeat across IPC versions. Check checkpointable drafts, restart choices, blockers and foreign services. Exercise timeout with a live candidate and confirm that the original, signed metadata and `outcome.txt` survive in the recovery directory or, if publication was unsafe, the private `.e-update-*` stage.
- Verify system installs take priority over inherited AppImage variables, reveal only the matching verified file and never execute a package manager. Check an unpacked image, extract-and-run, unsafe directories and manual/disabled packages expose no action. Repeat Windows and macOS runtime checks separately.
