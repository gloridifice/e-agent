<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T11:28:00Z completed-at=- archived-at=- -->
# macos-model-discovery

## Purpose
Mac Desktop finds the installed launchers but fails to populate two enabled providers. On the affected Apple Silicon machine the detached Pi helper reports unsupported through the managed POSIX launcher for Pi 1.10.0, while the same helper returns 11 models through the current release entry. The installed Homebrew Claude Code 2.1.197 is outside the qualified 2.1.185 version gate. A model shown by discovery must remain usable with the same qualified native adapter.

## Scope and acceptance
- Recognize the installed managed POSIX Pi layout in the existing read-only SDK resolver. Resolve the selected launcher and validated current release, verify the package and actual bin association, and reject malformed or unrelated shims. Never evaluate launcher text, run an interactive shell, load arbitrary workspace code or invoke Pi for discovery. Retain existing supported layouts, bounds, cancellation and offline behavior.
- Qualify exactly Claude Code 2.1.197 alongside 2.1.185 through the existing native compatibility gate. Keep the detected version consistent with the live initialization frame. Preserve safe launch, tool and approval checks, the separate usage-only exception and refusal of unqualified releases. Discovery still publishes only the confirmed idle model, not aliases or a hardcoded list. Synchronize the qualified version contract after verification. Do not broaden version acceptance if the real gate fails.
- On the affected Mac verify both installed CLIs through the product's detached discovery with a minimal desktop PATH and fresh isolated application state, and verify the resulting model picker entries are selectable. Compare Pi with the actual read-only release catalog. Exercise Claude's real installed CLI against the isolated loopback test service without real credentials or paid inference. Run focused positive and negative regressions, including existing launch routes and Windows compatibility. Record exact evidence and limitations. Never modify the user's installations, settings or stored catalogs for the test.
- No changes to provider registration, retry budgets, model cache format, credentials, routing, unrelated LAN delivery or the meaning of a successful probe. This is a distinct native compatibility fix, not a reopening of the original provider-picker experiment.

## Result
Pending — not completed.
