# Post-merge acceptance

Use the [risk map and evidence rules](implement.md). P0 covers wrong authority, data loss, disclosure or blocked input. P1 covers platform and workflow regressions. Both are necessary for full sign-off.

- [ ] 1.1 P1 — Establish the combined baseline and run structural checks.
  - Acceptance: Confirm both parents, no unaccounted product edits or conflict markers, locked workspace all-target checks, formatting, architecture tests and Doco checks. Verify IPC 46 rejects a mismatched peer. Record warnings and distinguish target dependency resolution from compilation.
- [ ] 1.2 P0 — Exercise modal ownership and composer controls on Windows.
  - Acceptance: In a hidden Desktop mock, preserve a draft while opening the globe, selecting a device, going back, entering a manual address, switching pages via pointer and Ctrl+Tab, paging a short viewport, and dismissing with Escape. Verify focus, unchanged underlying draft, no voice/send/global shortcut leakage, clickable single-line device cards, fixed outer bounds matching Settings, and 0 → 1 → 0 connected counts. Check local picker and permission controls after dismissal. Verify first-run setup and ordinary local startup remain distinct from the fixture.
- [ ] 1.3 P0 — Compare local paste with visitor paste and replay.
  - Acceptance: Paste a PNG and long text into both chat types; check local attachment handling versus no visitor scratch files. Confirm upload failure retains the draft, an older subscription cannot reopen the viewer, and a published image remains the same after the source changes or disappears and history is reopened. Confirm visitor restart does not restore private content. Use both UI and service evidence.
- [ ] 2.1 P0 — Verify permission, route and workspace isolation.
  - Acceptance: On isolated local and visitor sessions check observe → takeover → host reclaim, local default and override, one-time review, and unavailable host preference edits from a visitor. Local controls and catalog must not adopt remote defaults. Unshare/re-share one of two mounts and confirm old handles and results are unusable without losing the other mount. Exercise loss and reconnect without duplicate delivery or stale control.
- [ ] 2.2 P0 — Verify queued operations across takeover and retirement.
  - Acceptance: Check stale and current edits and removals against projected bodies. Run both native gallery variants (with/without upload) through host edit, visitor edit, approval and restart. Preserve the literal attachment example and host-only mapping. Check approval and acknowledgement loss, idle retirement and reservation/rejoin, including the unchanged local read-only launcher case. Record CLI version and synthetic transport separately.
- [ ] 3.1 P0 — Exercise native Apple Silicon input, clipboard and menus.
  - Acceptance: In an isolated app on macOS, confirm marked Chinese text consumes Enter/Escape before shortcuts, Command+V accepts TIFF as a PNG attachment, ordinary file decoding remains restricted, and Command+C/V versus Ctrl+C works in the terminal. Check menu actions during modal focus, including the synthetic device dialog in mock mode. Live macOS must not offer Windows-only LAN controls or issue spurious fleet errors.
- [ ] 3.2 P1 — Verify macOS window and process lifecycle.
  - Acceptance: Use the [native macOS checks](../../../../guides/testing.md#macos-checks). Verify title controls and drag/minimize/fullscreen, red close and Dock reopen preserving a draft, Command+W versus Command+Q, local IPC with isolated paths, GUI tool discovery, terminal cwd and owned job cleanup. Record OS, architecture and app identity. Do not infer native results from Windows or older builds.
- [ ] 4.1 Issue the independent acceptance verdict.
  - Dependencies: 1.1, 1.2, 1.3, 2.1, 2.2, 3.1, 3.2
  - Acceptance: The s-model reviewer gives task-level pass/fail/blocked evidence, prioritizes concrete regressions and states untested boundaries. Verify the current contracts still apply and rerun `doco check merge-regression-acceptance`. Do not mark the final gate complete while any case is unresolved.

## Verification

Pending independent execution. Physical two-device LAN qualification remains separate.
