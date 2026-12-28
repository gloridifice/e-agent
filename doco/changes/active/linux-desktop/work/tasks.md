# Execution tasks

- [x] 1.1 Establish [baseline](implement.md) and isolate the checkout.
  - Acceptance: Confirm branch, parent, submodule pin, toolchains, graph and platform gaps.
- [x] 1.2 Wire Linux UI and terminal clipboard dependency features.
  - Dependencies: 1.1
  - Acceptance: Locked Linux production graphs include Wayland and X11 GPUI plus CLI Wayland data control; check other desktop graphs separately.
- [ ] 1.3 Build all three executables and verify local launch and discovery.
  - Dependencies: 1.2
  - Acceptance: Locked Debug, Release and Preview builds; launch with a minimal desktop PATH and isolated roots, check service activation, CLI resume and orderly shutdown.
- [ ] 2.1 Qualify native interaction and attachments.
  - Dependencies: 1.3
  - Acceptance: On both compositors verify move, resize, scale, close, Chinese preedit/commit/cancel, shortcuts, text and image paste, file picker/drop, Preview, links and PTY input/interrupt.
  - Verification (window decorations only): `cargo check --locked --offline --target x86_64-unknown-linux-gnu -p e-desktop --bin e-desktop` passed with the local cross-check sysroot. Scoped rustfmt and whitespace checks passed. No compositor acceptance run; client controls, native move, snap, edge resizing and server decoration fallback remain unverified at runtime.
  - Corner follow-up: inspected the original Ubuntu, Fedora and Debian screenshots and the pinned Wayland/X11 decoration paths. The scoped locked offline Desktop binary check passed for `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`, as did scoped formatting and whitespace checks. No new visual or compositor acceptance.
- [ ] 2.2 Qualify agents and workspace Bots.
  - Dependencies: 1.3
  - Acceptance: Exercise supported installed native adapters, approvals, handoff, cancellation, recovery, Bot assignment and delivery through the sibling service. Record unavailable routes explicitly.
- [ ] 2.3 Integrate Linux correction credentials and speech.
  - Dependencies: 1.1
  - Acceptance: Isolated Secret Service round trip, absence, denial and removal; with consent verify capture, cancellation, cloud, both digest-pinned helpers and correction without persisting audio or credentials in application data.
- [ ] 2.4 Integrate shared identity and local volume checks; qualify remote use.
  - Dependencies: 1.1
  - Acceptance: Identity reopen and damage checks, local-volume admission, loopback and two-device pairing in both roles, resource scope, recovery and revocation. No gateway in Stable.
- [ ] 2.5 Integrate distribution-aware updates.
  - Dependencies: 1.3
  - Handoff: [Linux update acceptance](specs/update.md). Application implementation and validation remain with the Desktop owner.
  - Acceptance: Verify discovery, signed targets, confirmation, busy service refusal and verified process handoff without a presentation gate. Demonstrate durable previous-image retention, A → B → C rotation, failure and interruption safety and offline recovery without a GUI. Preserve package-manager ownership and disabled local channels.
- [ ] 2.6 Qualify Linux distribution and CI.
  - Dependencies: 1.2
  - Acceptance: Build Release and Preview on GNU/Linux x64. Verify AppImage launch, package-manager install and removal, identical installed binaries, helper pins, resources, desktop identity, both signed feeds and rejection of altered packages. Keep private keys out of builds. Test drafts offline only.
- [ ] 3.1 Run final checks and synchronize delivered current documents.
  - Dependencies: 2.1, 2.2, 2.3, 2.4, 2.5, 2.6
  - Acceptance: Record Linux workflow evidence, Windows and macOS regressions, formatting, Clippy, composition and Doco checks. Do not archive.

## Verification

- Partial 2.5: [Desktop update implementation, offline checks and native gates](update-validation.md). Host tests and Linux cross-checks include the [previous-version policy](update-validation.md#previous-appimage-25-windows-host-only) but do not qualify mounted updates, offline restoration or package-manager handoff. Keep this task open for native acceptance.

- 1.1: `git worktree list`, `git submodule status`, `rustup target list --installed` and Linux `cargo tree --locked -p e-desktop -e features -i gpui-pre-linux --target x86_64-unknown-linux-gnu` confirmed the clean base, pin, Windows host without an installed Linux target and Wayland-only baseline.
- 1.2: Locked Cargo feature trees for `gpui-pre-linux` and `arboard` include Wayland + X11 and Wayland data control respectively. Normal `e-server` edges exclude LAN by default and include it with the e-agent LAN feature. The client composition graph checks passed for Desktop and terminal on x86_64 GNU/Linux, x64 Windows MSVC and arm64 macOS, plus Linux Preview Desktop.
- Partial 1.3, 2.1–2.4: Rust 1.99.1, Windows host, worktree-local Linux standard library and Debian headers. `cargo check --locked --target x86_64-unknown-linux-gnu --bins` passed separately for `-p e-agent` and `-p e-desktop`. The combined three-bin check with the service LAN and Desktop Preview features passed for both Linux and Windows x64. Linux `--tests` type-check and `cargo clippy --all-targets --no-deps` passed for e-runtime, e-server, e-client, e-agent and e-desktop with LAN, direct visitor and Preview (Clippy warnings outside changed lines). `cargo fmt --all --check` and `git diff --check` passed.
- Partial 2.6: Windows checkout, python -I tools/package.py check, python -m unittest discover -s tools/distribution -t tools (9 passed), shell syntax and stub sibling dispatch with spaces, YAML local workflow inputs/job edges, `git diff --check` and `doco check linux-desktop` passed. Stable and Preview tests use synthetic archives and temporary Ed25519 key pairs, not production credentials. Verified the pinned upstream runtime and Sherpa archive digests. No Actions run. Linux publication requires the channel trust fingerprint; these disabled local packages do not qualify the [update handoff](specs/update.md).
- Partial 2.6, version correction: independent reads of the original Preview DEB control archive and RPM header confirmed `e-desktop-preview 0.0-1` versus application 0.5.0, as recorded on Debian 13 and Fedora 45. Release read `e-desktop 0.5.0-1`. Both local RPMs had header digests but no OpenPGP signature. The new [package identity](../../../../specs/configuration-and-storage.md#linux-distribution-and-update-metadata) regression failed before the fix and passed afterward. Windows distribution suite before splitting the native checks: 10 passed; one native comparator test skipped. The independent `dpkg` and `rpm` checks now include the exact `0.0-1` to `0.5.0~preview-1` transition. Both remain unrun. No VM or rebuild in this follow-up. Existing artifacts and checksums describe the old metadata. Next Linux run: execute the [package checks](../../../../guides/testing.md#linux-package-checks) and test upgrades from the retained Preview on both distributions.
- Partial 2.6, [Linux manifest limits](../../../../specs/configuration-and-storage.md#linux-distribution-and-update-metadata): verified the old fixture's detached signature despite its 536870913-byte CLI entry. The regression reproduced unbounded generation before the fix. With small files and simulated sizes, generation and recheck accepted 1, 536870911 and 536870912 bytes for each download and rejected 0 and 536870913. Stable and Preview signing refused the oversized CLI before writing any signature. On Windows, python -m unittest discover -s tools/distribution -t tools -v reported 11 passed and 2 skipped (no `dpkg` or `rpm`). Both python -I tools/package.py check and its `--variant preview` run passed, as did `doco check linux-desktop`. No native rebuild or live publication.
- Partial 1.3, 2.3, 2.5, 2.6: [Ubuntu optimized package run](ubuntu.md#optimized-package-run-26-partial) and [native update checks](update-validation.md). Both local variants built, launched on read-only FUSE and via installed DEB entries, passed inventory and dependency checks, and were removed without deleting application state. All eight transferred downloads matched their guest digests. RPM installation, other desktops, CI publication baseline, physical speech and signed update integration remain pending.
- Partial 1.3, 2.1–2.4: [Ubuntu GNOME VM run and reproduction](ubuntu.md). All three Debug binaries linked and ran. Wayland, XWayland smoke, PTY, CLI resume/control, local fixture sessions, Bot and loopback checks are **not** optimized builds, a native X11 session, provider or physical-device acceptance. The mixed-adapter parity fixture stops at Unix DSH cancellation. See the separate optimized package evidence above. macOS compilation and regression runs remain pending.
