# Execution tasks

## P0 — shared styling and actions

- [x] 1.1 Implement the [shared geometry, surface and state rules](implement.md).
  - Acceptance: compact, default and large controls share sizing rules. The default action has a visible fill and weak 2 px inset; hover, press and disabled treatment do not shift content. Ghost chrome stays unframed at rest.
- [x] 1.2 Apply action roles in Settings and show them in the native gallery.
  - Dependencies: 1.1
  - Acceptance: default, primary, ghost, danger and final danger actions are distinguishable. Property buttons no longer replace hover fills. Save remains inactive without edits. Navigation and composer remain quiet.
- [x] 1.3 Verify P0 and pause for visual review.
  - Dependencies: 1.2
  - Acceptance: check the build, focused interactions, formatting, Clippy, style guide and Doco. Inspect and leave the mock and gallery open for the user.

- [x] 1.4 Correct the single-line input and searchable select frames reported during P0 review.
  - Dependencies: 1.3
  - Acceptance: Name and the closed font selector match the standard control radius and weak 2 px inset; focus and menu opening remain visible without a second resting frame. Check the gallery, mock and embedded search field.

## P1 — property controls

- [x] 2.1 Align fields, selects, stepper limits and choice controls.
  - Dependencies: 1.4
  - Acceptance: peer controls align with one frame, preserve editing and selection, and indicate unavailable steps at both limits.
- [x] 2.2 Refine property rows, switch feedback and hint contrast.
  - Dependencies: 2.1
  - Acceptance: labels and controls reflow in compact layouts, disabled switches are inert, and legibility improves without changing tool activity colors.

## P2 — validation

- [x] 3.1 Expand the gallery and finish product verification.
  - Dependencies: 2.2
  - Acceptance: compare control states and property groups across themes, Chinese and English, compact widths, reduced motion and 75–200% zoom. Run relevant checks, review documentation and record results.

## Verification

- P0: `cargo fmt -p e-desktop --check`, `git diff --check` and `cargo build --locked -p e-desktop --bin e-desktop --example components` passed. `cargo clippy --locked -p e-desktop --all-targets --no-deps` passed with the existing argument-count warning in content.rs. `cargo test --locked -p e-desktop --bin e-desktop -- ui::menus::settings::shortcuts::tests` passed all 19 tests.
- Inspected the gallery in Ferra, Dark and Light. The disabled example did not replace the previous action feedback. Cutty captures confirmed distinct hover, press and release fills without moving the default label. Inspected mock General, Appearance, Input and Keyboard Shortcuts, including inactive Save and aligned font-size controls. The final mock and gallery are open on Appearance and Controls. Updated the desktop style guide. No live installation or deletion was exercised.
- P0 review: rebuilt both targets and inspected the gallery's Name field, open and closed font picker, embedded search and the mock Appearance rows. A clipped outer focus ring in the first pass was replaced with a tinted inset. `cargo fmt -p e-desktop --check`, `git diff --check` and the two focused tests for keyboard ownership and picker focus passed.
- Follow-up review accepted: rebuilt both targets. Gallery pixel comparison in Ferra confirmed Name and Notes use #302E32; only the caret changed on Name focus. Select kept its distinct fill. P0 accepted.
- P1.1: inspected gallery fields, popup selection and synchronized segment/check selection in both directions. Repeated clicks stopped at 0 and 6 in the gallery and at 10 and 24 px for the mock monospace font. Checked custom shell controls, voice engine changes and local model selection. No installation or live backend was used.
- P1.2: verified the full switch row from both label and track. Clicking either part of the disabled gallery switch left status indicators unchanged. Inspected hints and compact Settings at 560 logical px, including stacked font labels, single-column zoom and wrapped help. No activity palette changes.
- P1 review: separate choice buttons now fade in place with dot/check markers. Rebuilt both targets, checked formatting and diff whitespace, and inspected hover, selection and reduced-motion switching in the gallery plus Voice Input and Terminal in mock Settings. Contiguous segments retain sliding highlights.
- P1 verification: desktop and gallery builds, scoped formatting, diff checks and scoped Clippy passed (existing argument-count warning in `content.rs`). `cargo test --locked -p e-desktop --bin e-desktop -- ui::menus::settings::shortcuts::tests content::rows::tests` passed all 20 tests.
- P2: built the mock and native gallery. Checked the new Control states page with both step limits, reset, on/off and disabled switches, text entry, clearing, and a disabled empty-field action. Checked gallery zoom endpoints, locale changes, reduced motion, compact scrolling, menus and a 200% dialog. The gallery now uses the product zoom bounds.
- P2 product comparison: at 560 logical px, checked Voice Input in Ferra (Chinese 200%, English 150%), Dark (Chinese and English 75%) and Light (Chinese 125%, English 200%), with normal and reduced motion represented. Fixed overlap between wrapped local models and dictation at 150% and 200% and rechecked both. Also inspected Appearance, General, Input, Keyboard Shortcuts and Terminal at selected widths and zoom levels, including scrolling and the font popup. No real download, installation or deletion performed.
- P2 checks passed: `cargo build --locked -p e-desktop --bin e-desktop --example components`, `cargo fmt --all --check`, `git diff --check`, scoped desktop Clippy (existing argument-count warning in `content.rs`) and the 20 focused keyboard and transcript tests above. Updated the native gallery guide.
