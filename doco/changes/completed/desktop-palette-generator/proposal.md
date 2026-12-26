<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-26T10:57:33Z completed-at=2026-12-26T11:45:24Z archived-at=- -->
# Generate desktop daylight colors from Ferra's roles

## Purpose
Adjusting each swatch by hand loses the relationships between reading surfaces, controls, text and status colors. Preserve the desktop Ferra color schema while exploring coherent daylight scales from a few reproducible inputs.

## Scope and acceptance
Provide a local, offline generator separate from the manual comparison. Use OKLab lightness and OKLCH hue and chroma to derive a neutral surface ladder, text hierarchy and independent accent and semantic colors. Base the roles on the native Ferra palette. Keep output within sRGB, show measured contrast for the quantized pairs and let the user inspect all roles, preview changes, reset and export a reproducible [colors] table. Verify the math against independent reference values, the keys against the checked-in TOML and the interaction in a browser. Do not modify the clients, website, built-in presets, settings or current contracts.

## Result
Delivered the [offline generator](../../../../tools/desktop-palette/index.html) under `tools/`. Its defaults reproduce the selected daylight recipe. The preview, role table and contrast report share the same quantized colors as the TOML export.

Verification: Offline Chromium loaded the local assets, changed and restored parameters, switched scenes, reset the palette and downloaded the expected TOML. All 25 roles match Ferra's schema. The selected colors round-tripped through browser sRGB and matched independent D65/XYZ calculations. Checked scale ordering and 24 contrast pairs for the selection and 1,080 other settings. The report flags both selected accent text pairs below 4.5:1.
