# Implementation design

## 1. Baseline and goals

At 3fcaeb4 the component worktree was clean. In the desktop [action module](../../../../../crates/e-desktop/src/components/action.rs) the three text variants share a transparent rest fill. Settings callers paint over it. `surface.rs` already provides a faint inset shadow. The gallery and product share the private component library.

## 2. Overall approach

Keep visual policy in components. Share geometry and stroke with compound controls, not with navigation highlights. Settings chooses the semantic action; its existing callbacks, focus, stable IDs and command gates stay in the host. No retained state beyond existing GPUI hover transitions, I/O, persistence or dependency changes.

## 3. APIs and data model

Provide compact, default and large control metrics (26/32/38 logical px at default scale; 6/8/10 px reference radii respecting theme overrides). Provide default, ghost, primary, danger and danger-primary actions. `button` defaults to neutral, `button_with` selects a role. Provide an explicit disabled rendering path without a live click callback. Preserve compact transparent workspace chrome. Keep native input entities and choice state host-owned.

## 4. Algorithms and rules

Resolve theme values each render. Paint a faint 2 px inset stroke without layout borders; distinguish actions by fill and foreground, not stronger outlines. Hover interpolates from the rest fill, press replaces it, disabled suppresses pointer response, and host-provided keyboard focus gets a visible cue. Respect reduced motion. Keep geometry constant between states. Use the shared outer frame for the property stepper. Following P0 review, apply the same radius and faint inset to native single-line fields and select triggers. Keep native focus ownership and dropdown list behavior. The outer Kit focus ring was clipped in the scroll viewport. Tint the inset only on select focus. Text inputs match the Notes background and retain their resting inset on focus. Never frame an editor twice inside a search surface. Use the same ranges for step availability and typography clamping. Keep search, selection and keyboard navigation inside the native list. Reserve sliding layers for contiguous segments. Separate choice buttons use local 120 ms hover and selection fades and crossfade a muted dot with a check in a fixed slot. Bind toggle actions once on the property row; disabled rows must have no listener.

## 5. Fixed decisions and discretion

The 2 px low-contrast inset, role meanings and pause after P0 are fixed. Blend amounts and example labels may be tuned by inspection. In P1, align field frames without stacking borders, expose bounds through the caller, and keep selection separate from hover. Do not extend the API of the pinned vendor library. P0 was accepted. Implement both P1 tasks together and leave P2 for a separate review.

## 6. Verification and documentation impact

Check the isolated mock and native gallery for aligned actions, disabled states, legible fills, stable hover and unchanged workspace chrome. Run focused desktop interaction tests, formatting, scoped Clippy and Doco checks. Update the desktop style guide for delivered roles only. Architecture, storage and interaction contracts remain unchanged.
