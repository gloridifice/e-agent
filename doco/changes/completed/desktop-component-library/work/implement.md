# Implementation design

## 1. Baseline and goals
At 3a9aa0d the clean desktop binary defines common controls in ui.rs and its children. content.rs imports UI helpers. ui/effects.rs mixes element state with Dock and session transitions. Settings, voice, menus and keyboard hints each repeat visual conventions. The pinned yummy-gpui supplies IconButton, OptionsPopup, SlidingHighlights and Transition; GPUI Kit supplies text editing. No independent application component target exists.

## 2. Overall approach
Add a library target in the existing private package, not a new package. Share DesktopAssets, theme and typography between binary and example. Put components in src/components with family modules re-exported through components.rs.

## 3. APIs and data model
Components take presentation values, stable element IDs and App/Window, returning Div, Stateful<Div>, native controls or IntoElement. Use small constructor functions for composed styles, configurable controls where necessary. Preserve native builder methods, disabled/accessibility behavior and callback types. Do not import Desktop, ui, port or live into the library. Avoid a second palette. Keep host-specific status mapping and keyboard handling in the application. Local module and method names are discretionary.

## 4. Algorithms and rules
Reuse existing IDs/namespaces and highlight tracks; keep retained editor entities in owners, not render. The application binds actions, propagates or suppresses input, controls modal lifetime, and decides selection. Keep exiting items inert, animations interruptible and reduced motion immediate. Reuse existing hover, list sampling and layout algorithms, not a new per-frame timer. Preserve typography scaling, settings state and hit regions. No IPC, durability, concurrency or error policy changes.

## 5. Fixed decisions and discretion
Preserve the shared package boundary and existing interaction semantics. Keep the pinned vendor untouched unless a separately verifiable, missing general capability is required.

## 6. Verification and documentation impact
`cargo run -p e-desktop --example components` opens an isolated GPUI window from examples/components.rs. Reuse installed fonts and presets with no user overrides or files; local fields, selection and callbacks exercise real controls. Show interactive families and state variants, including theme, scale and reduced motion. Report window creation errors rather than failing silently. Compare mock screenshots and example screenshots, inspect dark/light states and narrow layouts. Check formatting, Clippy and targeted interaction tests. Document the package boundary and example command in current architecture and development guidance. Existing behavior contracts remain authoritative.
