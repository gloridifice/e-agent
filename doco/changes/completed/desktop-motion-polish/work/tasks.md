# Desktop motion

- [x] 1.1 Align menu and settings motion.
  Acceptance: keyboard and hover remain independent; controls respect reduced motion.
- [x] 1.2 Polish attachments, navigation, conversation feedback and website links.
  Acceptance: local transitions preserve immediate interaction and stable identities.
- [x] 1.3 Remove the Preview footer.
  Acceptance: no bottom source button or reserved space; original data remains available.
- [x] 2.1 Update current guidance and validate the desktop.
  Dependencies: 1.1, 1.2, 1.3
  Acceptance: scoped checks and demo launch recorded with limitations.

## Verification

- Workspace and submodule format checks passed. Workspace Clippy passed with warnings outside the edited desktop code; submodule all-targets Clippy passed with warnings denied.
- Eight scoped desktop tests passed for Preview rendering and legacy state, keyboard ownership, activity folding and attachments. The submodule popup test passed for scrolling to the focused choice and outside dismissal.
- The locked desktop binary built and opened in Windows `--mock` mode with a new temporary state directory. Visual checks showed the Preview header copy control without a footer and distinct model hover, keyboard focus and check marks. Other transitions were not individually measured frame by frame. The demo remains open.
- The superproject gitlink is unchanged; the submodule changes are local and must be integrated separately for a clean checkout.
