# Execution tasks

- [x] 1.1 Establish headless platform mechanisms and secure macOS root selection
  - Design: [implementation](implement.md)
  - Acceptance: Absolute search paths work with a minimal environment, aliases work without accepting arbitrary links, development is isolated, explicit overrides win.
- [x] 2.1 Migrate duplicated lookup and environment handling
  - Dependencies: 1.1
  - Acceptance: Native discovery, launch and child environment agree, without changing agent-specific restrictions or introducing a GUI dependency.
- [x] 3.1 Adapt terminal bindings, protocol handling and diagnostics
  - Acceptance: Help and overrides agree, multiline input and paste do not dispatch, enhanced input restores, and the Unix probe reports events.
- [x] 4.1 Adapt desktop chrome, edit behavior, input, clipboard and terminal
  - Acceptance: Native app window, menu and key handling work; terminal options describe available Unix shells, copy differs from interrupt and shell commands run in the correct directory.
- [x] 5.1 Complete process supervision and dictation delivery
  - Acceptance: Owned work is cleaned up; macOS permission and helper verification paths exist and local speech engines run on Apple Silicon.
- [x] 5.2 Package and automate arm64 delivery
  - Dependencies: 5.1
  - Acceptance: Build and verify CLI and DMG with executable siblings, privacy metadata, signature verification, optional notarization and CI.
- [x] 5.3 Verify the integrated product and synchronize current documents
  - Dependencies: 2.1, 3.1, 4.1, 5.2
  - Acceptance: Record independent Sol acceptance with real PTY, native Pi, desktop, service and package evidence, regression checks, explicit untested external gates and current contract updates.

## Verification

Apple Silicon, macOS 14.7.4, Rust 1.99.1, Node 26.7.0, Pi 1.10.0. Implementation: GPT-6.3 Astra high. Independent acceptance: GPT-6.2 Sol high. Local reports in /private/tmp/e-mac-delivery/evidence/ include commands, fixture paths and observed results. These are host-local acceptance artifacts, not repository links.

- 1.1–2.1 (platform-sol.md and process-sol-final.md): Simultaneous installed and development services used different databases and private sockets. Explicit overrides, both system aliases and six-agent discovery under minimal PATH passed. Unsafe links and writable ancestors were rejected without creating state. The two initial storage failures passed after correction.
- 3.1 (tui-sol-final.md, input-probe.log, tui-release/latest.YDRcC7/results.txt): Real Darwin PTY, installed Pi and loopback responses: `settings,pi-handled,pi-command,pi-route` passed. The independent runner verified remapping, multiline drafts, bracketed paste, enhanced input and TTY restoration. Replayed the runner on the extracted release pair to verify the exact packaged bytes. Both diagnostic examples reported key and paste events and restored the terminal.
- 4.1 (desktop-sol-final.md): The actual signed app, sibling service and installed Pi completed two independent conversations. PID-scoped AX and key events verified the native window and menus, Unicode and multiline editing, both terminal placements, cwd, interrupt, tab close, quit and cleanup. GPUI tests covered TIFF conversion and copy versus interrupt; no host clipboard contents were used.
- 5.1 (process-sol-final.md, package-sol-final.md, desktop-final.log): After fixing exited-leader cleanup, Darwin zombie handling and failed version probes, all 46 process checks passed; no remaining members across 58 fixture groups. Claude, Antigravity, Cursor and shared Pi suites passed. Both mounted helpers transcribed the synthetic reference sentence; cloud transport used a loopback endpoint.
- 5.2 (package-release-final.log and package-sol-final.md): The [packager](../../../../../tools/macos/package.py) with `--helpers-dir DIR` produced an optimized CLI tar and ad hoc DMG. Independent checks covered byte-identical siblings, five arm64 executables, signatures, microphone metadata, helper pins, notices and read-only mount/detach. Workflow YAML, shell syntax, signing isolation, PR filters and failure gates passed offline review. CLI SHA-256 `4875a570997fe5db09f9503a1794faeefa61cc7cd178e99e0cf89857035b8811`; DMG `b018bfeba8901d2aa1f6609332187b677f974aebb808e0ce1d91b32776b00ce5`.
- 5.3: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked --offline` and scoped runtime (6), frontend (2), TUI (131), Desktop (55), server (22) and architecture (12) checks passed. Clippy still emits warnings. Two local build scripts warned that rust-objcopy could not load libLLVM; the packaged executables passed native dependency checks. Updated architecture, host, storage, interaction, key mapping, development and testing contracts.

External gates not claimed: physical terminal families, real IME and clipboard interoperability, microphone consent and capture, hosted models or transcription, Windows/Linux execution, Intel Macs, hosted CI, Developer ID, notarization, Gatekeeper and publication.
