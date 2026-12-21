<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T11:28:00Z completed-at=2026-12-19T11:41:35Z archived-at=2026-12-21T07:27:56Z -->
# macos-model-discovery

## Purpose
Mac Desktop finds the installed launchers but fails to populate two enabled providers. On the affected Apple Silicon machine the detached Pi helper reports unsupported through the managed POSIX launcher for Pi 1.10.0, while the same helper returns 11 models through the current release entry. The installed Homebrew Claude Code 2.1.197 is outside the qualified 2.1.185 version gate. A model shown by discovery must remain usable with the same qualified native adapter.

## Scope and acceptance
- Recognize the installed managed POSIX Pi layout in the existing read-only SDK resolver. Resolve the selected launcher and validated current release, verify the package and actual bin association, and reject malformed or unrelated shims. Never evaluate launcher text, run an interactive shell, load arbitrary workspace code or invoke Pi for discovery. Retain existing supported layouts, bounds, cancellation and offline behavior.
- Qualify exactly Claude Code 2.1.197 alongside 2.1.185 through the existing native compatibility gate. Keep the detected version consistent with the live initialization frame. Preserve safe launch, tool and approval checks, the separate usage-only exception and refusal of unqualified releases. Discovery still publishes only the confirmed idle model, not aliases or a hardcoded list. Synchronize the qualified version contract after verification. Do not broaden version acceptance if the real gate fails.
- On the affected Mac verify both installed CLIs through the product's detached discovery with a minimal desktop PATH and fresh isolated application state, and verify the resulting model picker entries are selectable. Compare Pi with the actual read-only release catalog. Exercise Claude's real installed CLI against the isolated loopback test service without real credentials or paid inference. Run focused positive and negative regressions, including existing launch routes and Windows compatibility. Record exact evidence and limitations. Never modify the user's installations, settings or stored catalogs for the test.
- No changes to provider registration, retry budgets, model cache format, credentials, routing, unrelated LAN delivery or the meaning of a successful probe. This is a distinct native compatibility fix, not a reopening of the original provider-picker experiment.

## Result
Detached Pi discovery now resolves the installed managed POSIX launcher without running it. Claude Code 2.1.197 is qualified alongside 2.1.185; a live initialization frame must still match the version detected at launch. The 2.1.330 usage-only exception remains separate.

## Verification
- On Apple Silicon macOS 14.7.4, Desktop's live driver started with fresh application state, a temporary home linked to the installed Pi 1.10.0 launcher, a minimal GUI-style PATH, and synthetic auth only. Its 16 Pi models matched the installed release's offline SDK catalog for that profile. Installed Homebrew Claude Code 2.1.197 returned one confirmed idle model. The GPUI test window selected an exact model for each backend with arrow keys and Enter, without submitting a prompt or changing the attached session route.
- The [Claude compatibility gate](../../../guides/testing.md#claude-code-compatibility-gate) passed with `--real-claude` against the installed Homebrew CLI and isolated loopback service: context, streaming, one-time write review, interruption, and no-auth diagnostics. The deterministic gate passed on macOS and Windows, including refusal of the usage-only version for live launch and of a different qualified version in a live init frame.
- The [Pi discovery test](../../../guides/testing.md#pi-detached-model-discovery) reproduced the POSIX failure before the fix and passed after it on macOS. Direct entry and npm/managed Windows shim cases also passed on Windows.

No live provider calls, real credentials, or changes to installed software or user settings. Picker coverage used a GPUI test window, not the running Preview app, a Finder launch, or physical input. The Mac used Homebrew Node; an installer-managed-Node-only environment was not tested.
