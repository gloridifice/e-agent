# Independent multi-client acceptance

Baseline checkout: `3403f064` (same production sources and tests as `c7e48bca`; only the change package differs). Apple Silicon macOS, Rust 1.99.1, Node 26.7.0. Commands ran offline from the QA worktree, with Cargo jobs limited to two and app settings, state and workspaces isolated. No native window, credential store, signing, hosted provider or physical device was used.

## 1.1 — starting point confirmed

Independently ran `cargo tree --locked -p PACKAGE -e normal --target TARGET --prefix none` for `e-desktop`, `e-agent` and `e-tui` on `aarch64-apple-darwin` and for `e-client --features lan` on `aarch64-apple-ios-sim`. The four normal dependency closures match [the baseline](baseline.md). `rg -n 'e_server\b' crates/e-desktop/src` found 34 lines (30 production, four test-only), covering the storage, probes, contexts, drafts, title and usage owners listed there. `crates/e-client/src/fleet.rs` holds a `LocalHost`; it uses `connect_or_launch` to create the link owner and constructs `Visit` from the local IPC handle. An iOS dependency tree for that package is not a remote-only client.

## Composition gate

Use `node tools/acceptance/client-composition.mjs` from the revision being checked (an absolute script path works from a disposable checkout). Run `desktop`, `tui`, `terminal`, `native-ui` and `mobile --package <Rust composition>` separately. The default is a locked normal-edge graph check followed by a locked isolated-target build; use `--graph-only` for dependency proof alone and `--target` for another supported triple. For a direct-only composition, pass `--no-default-features` and the candidate's `--features` to both checks. Use `--visitor-package e-runtime` when the reviewed driver lives there rather than in `e-visitor`; checking the driver as the root does not qualify a mobile shell. The gate reports forbidden transitive package paths and the resolved root and mobile driver feature sets. No package or feature result establishes module-level authority, Swift app behavior, or end-to-end acceptance.

On the baseline, `tui` and `terminal` passed in graph-only mode. `desktop` was rejected for `e-desktop -> e-server`; treating baseline `e-client --features lan` as mobile was rejected for missing the shared visitor driver. There is no baseline mobile app or `e-native-ui` package. In a disposable Cargo workspace, a facade two edges below Desktop and an iOS-simulator-only facade three edges below Mobile both failed for their transitive server edge; a dev-only TUI → native UI edge did not fail. Minimal clean fixture graphs also built for TUI and native UI on Darwin and for Mobile on the iOS simulator triple. In a second disposable graph, `--no-default-features --features direct-only` built an iOS shell reaching its `e-runtime` driver, while restoring defaults exposed and rejected `e-mobile-shell -> e-runtime -> e-agent-store`. A driver-root graph passed without claiming a shell, expecting the wrong driver package failed, and `e-native-ui -> ui-theme -> e-agent-store` was rejected. Those controls qualify the gate, not the products.

## Baseline behavior exercised

| Check | Observation |
| --- | --- |
| `cargo build --locked -p e-agent --bins` | Built both sibling executables. |
| `e --help`; `e-server --help`; `e --state-dir <private empty root> resume` and `history list` | Both help commands exited successfully. The offline CLI was copied without its service sibling, returned empty lists, and created no service lock. An initial mode-0755 state directory was correctly rejected; the rerun used mode 0700. |
| `node tools/accept.mjs --no-build --only settings` | Real `e` and sibling service: Help and Behavior navigation worked; the unsupported Retry option was absent. |
| `node tools/accept.mjs --no-build --only antigravity-tui` | Real TUI and sibling service using the compiled ACP peer: two one-time reviews, streamed progress before response, no cross-session text, permission change and visible background tool. No installed agent or inference provider. |
| `cargo test --locked -p e-desktop --bin e-desktop <filter>` | One pass each for `fixture_preferences_are_exact_and_isolated_between_drivers`, `gallery_fixture_reads_only_new_samples_after_reattach`, `offline_project_refusal_distinguishes_lease_from_empty_private_checkpoint`, `shared_history_takeover_and_rejection_without_native_activation`, and `private_drafts_scope_files_and_preserve_unreadable_data`. This exercises the driver and storage, not Desktop window input, rendering or the release gallery. |
| `cargo test --locked -p e-server --features lan retries_back_off_but_never_restart_the_recovery_deadline` | One matching test passed. Unmatched integration targets were not counted. |
| `cargo test --locked -p e-runtime --features lan --lib lan::admission::tests` | Ten functional loopback admission cases passed. This does not exercise a Desktop proxy or a standalone visitor driver. |

The repository's `crates/e-agent/tests/lan_service.rs` and desktop `remote_history_stays_on_host_across_desktop_takeover_and_restart` cases are Windows-gated; macOS did not run those unchanged tests. `doco context multi-client-architecture` could not run because `doco` was not on PATH; the active package, execution reference and current contracts were read directly.

## Pinned native-platform candidates

Both comparisons use base `3403f064`. The candidate worktrees stayed clean. These results cover only the named slices.

### 3.3 — native UI, `227d1ffb`

The Darwin normal-edge graph passed for native UI, TUI and terminal. Independent `cargo test --locked -p e-native-ui --lib content::` passed nine cases; `cargo test --locked -p e-desktop --bin e-desktop content::` passed 15. Two fixture driver checks passed (preferences isolation and new-only gallery reads across reattach). Six more Desktop cases passed: Preview refresh/copy and protected content, matching-host-read-only images, remote file links in Markdown and tables, gallery reflow, theme override fallback, and paging/Preview. The GPUI tests used simulated input, not a live desktop. `cargo build --locked -p e-desktop --example components`, the website build, and a byte-for-byte staging check of the three moved license files passed. The Rust runs warned that the toolchain's optional debug stripping could not load `libLLVM.dylib`.

No code blocker found in the checks run. Before closing the slice, synchronize the current architecture and repair the moved component, icon and Ferra links in `doco/guides/desktop-style.md`, `doco/guides/development.md` and `doco/specs/configuration-and-storage.md`. The gallery was built but not visually exercised; Windows hidden capture and native interaction, packaging and live LAN were not tested. Desktop's existing server edge is outside 3.3.

### 1.2 and iOS identity prerequisite — `2432c6a5` + `14b0cdbc`

**1.2 passes with a concrete Android blocker.** `cargo check --locked -p yummy-gpui --target aarch64-linux-android` reproduced E0463 (missing target `core`); no `adb`, `sdkmanager` or local Android SDK was present. The Android normal graph resolved `gpui-kit`/`gpui-pre` without a platform adapter; the kit excludes providers on Android and the platform selector has no Android arm. No renderer selected; build, touch, IME and surface lifecycle remain unqualified.

**Identity prerequisite passes build and source checks, not independent Keychain runtime qualification.** The locked `e-runtime --features lan` iOS simulator build and macOS check passed. The iOS normal graph with `--no-default-features --features lan` passed as a package-only check. The loader creates on item-not-found only, reloads after duplicate add, and rejects wrong protection, bad data and other Keychain errors without fallback; the iOS `listen` guard runs before binding. The candidate records positive, negative and relaunch results from an isolated simulator app. The independent attempt to reuse that probe on a fresh disposable simulator timed out at boot readiness before launch and cleaned up the simulator. No signing, physical device, device-lock behavior, visitor admission, shell or hosting workflow was tested.
