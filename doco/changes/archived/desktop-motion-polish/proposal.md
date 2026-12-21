<!-- doco:lifecycle v=1 created-at=2026-12-14T12:33:56Z completed-at=2026-12-14T13:00:04Z archived-at=2026-12-21T07:26:26Z -->
# desktop-motion-polish

## Purpose
Menus, attachment controls and settings snap between states next to animated workspace controls. Make equivalent interactions feel consistent and reclaim the Preview footer.

## Scope and acceptance
Animate pointer and keyboard feedback independently in desktop menus. Smooth local changes in settings, attachment controls, conversation strips and navigation, and website hover colors. Remove the Preview source footer without losing access to original data. When only child agents run, keep the desktop session active in the tree but clear the main indicator and restore Send. Give each child a separate stop action. Keep actions immediate, respect reduced motion, avoid history replay and preserve direct Preview replacement. Update the desktop style guide, verify the desktop build and launch the isolated demo. No terminal behavior or server protocol changes.

## Result
Delivered shared picker highlights, local desktop transitions and website hover feedback. Preview has no source footer; original copy and direct snapshot replacement are unchanged. Formatting, Clippy, scoped desktop and option-list tests, the locked build, and the isolated Windows demo passed. The demo showed separate mouse hover, keyboard focus and the checked model. The reusable component changes remain uncommitted in the submodule.
