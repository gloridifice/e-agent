<!-- doco:lifecycle v=1 created-at=2026-12-16T08:16:40Z completed-at=2026-12-16T08:51:39Z archived-at=2026-12-21T07:25:48Z -->
# Desktop component library

## Purpose
Common controls and motion live beside desktop commands. Shared styling is hard to discover or inspect without navigating real sessions. Give the app and an interactive showcase one implementation of every common control family.

## Scope and acceptance
- Make the desktop package's library target the home of application components, assets, typography and theme. Cover actions, icons, labels, badges, input and search, choices, toggles, settings rows, surfaces, dialogs, shortcuts, menus, highlights, handles and common transitions. Use them in the desktop, not just in samples.
- Keep session state, focus policy, commands, persistence, custom workspace geometry and domain renderers in their owners. Preserve the native interaction and style contracts, including zoom, hit targets, reduced motion and selection. Reuse Kit and yummy-gpui rather than forking them. No vendor publication, service protocol, storage or website changes are required.
- Provide a runnable native `components` Cargo example with interactive controls, preset switching, scaling and motion preferences, using local state without a service. Compare representative desktop screenshots before and after, inspect the example, fix regressions and leave it open for review.

## Result
The desktop and native `components` example now share controls, theme, fonts and assets through the private package library. The host retains commands, persistence and focus policy; the existing pinned Kit and yummy-gpui primitives were sufficient. Verified nine desktop mock scenarios and all five gallery pages, including narrow and light layouts. The desktop and example built, 27 targeted tests passed, and formatting and Clippy completed with existing lint warnings.
