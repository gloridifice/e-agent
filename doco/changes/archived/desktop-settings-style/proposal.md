<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T10:15:30Z completed-at=2026-12-21T08:05:40Z archived-at=2026-12-21T08:05:43Z -->
# desktop-settings-style

## Purpose
Appearance has uneven font columns and a long stack of controls. Repeated shortcut actions crowd out bindings, and recording replaces the list.

## Scope and acceptance
Use compact, low-decoration Settings with icon navigation, a responsive 900 × 700 modal and a roughly 200 px sidebar. Align theme, font and fallback pickers, sample text, two-column zoom and motion controls; match General and Input. Group shortcuts by scope with keycaps, hover actions, a local recording overlay, pending markers and fixed search and save controls. Preserve all commands, explicit save, validation and localization. Verify the two main pages in a demo, run focused interaction checks and build the Windows installer. No configuration or action schema changes.

## Result
Implemented compact Settings, aligned Appearance controls, grouped shortcut editing and responsive navigation.

Verification: Inspected Chinese and English demo windows, including a narrow window, key capture, the action menu and independent list scrolling. A temporary F1 → F2 edit survived restart. Four focused desktop tests, formatting and Clippy passed (existing dependency warnings). Built the unsigned Windows x64 installer and portable ZIP; installation was not exercised.
