<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-26T11:24:26Z completed-at=2026-12-26T12:04:03Z archived-at=- -->
# Apply the selected daylight palette to Desktop Light

## Purpose
Desktop Light uses pure white for most of the reading area. Adopt the user's selected Ferra OKLCH daylight palette without changing other consumers of the shared presets.

## Scope and acceptance
Use the supplied 25 color values for Light in the native desktop and its fixtures. Keep the current radii, preset identity, default selection, live switching, partial override precedence and invalid-file fallback. Keep Ferra, Dark, the website, mobile, TUI and the native gallery unchanged. Verify the asset against the chosen generator parameters, run the scoped theme test and inspect a hidden Windows desktop fixture. No settings migration or change to the public theme file format.

In Light settings, put the darker surface on the navigation rail and the lighter panel behind the content, including during exit. Since the new activity color is text ink, use the neutral active color for opaque control selections. Verify these backgrounds and switching between presets in the native fixture.

## Result
Shipped the selected 25 colors as a Desktop-only Light layer before user overrides. Settings uses a darker rail and lighter body in Light, and opaque control selections use the neutral active fill. Other presets and the shared theme assets are unchanged.

Verification: The generator download matched the embedded palette exactly. The Windows build, scoped override and appearance tests, and workspace formatting check passed. In a 2400 × 1600 hidden mock, verified live switching through all presets, Light restoration after restart, partial and invalid overrides, and sampled both columns in General, Appearance and Input. The code, tool and brief conversation views no longer had a pure-white panel.
