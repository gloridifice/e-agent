# Execution tasks

- [x] 1.1 Integrate the browser reference and inset dependent row hit targets.
  - Acceptance: The standalone page builds and nested hover backgrounds leave a visible gutter.
- [x] 1.2 Implement the native settings surface and navigation.
  - Design: [implementation](implement.md)
  - Acceptance: The host retains its editors. Settings search, attachment navigation, the General paste threshold and keyboard routing work in the original centered dialog.
- [x] 1.3 Apply property groups and inline previews.
  - Dependencies: 1.2
  - Acceptance: The controls remain usable when collapsed and nested hover surfaces are inset. Appearance previews follow current values.
- [x] 2.1 Verify the design and update the current interaction and development documents.
  - Dependencies: 1.1, 1.2, 1.3
  - Acceptance: Check the website build, native fixture and relevant Rust checks. Record remaining limitations.

- [x] 2.2 Apply the shared settings hierarchy to the LAN dialog.
  - Acceptance: Keep disclosure separate from sharing and connection actions. Check inline validation, fingerprints, long project paths and pairing controls in normal and compact offline fixtures.

- [x] 2.3 Group related Desktop settings and use the Ferra rail background across the dialog.
  - Acceptance: Inset dividers align with setting labels, with no rule at the ends of a group. Selection, scrolling, disclosure and responsive controls still work.

- [x] 2.4 Simplify the Settings header and language choice.
  - Acceptance: The page title shares one row with its actions. General shows the current language without wrapping a row of buttons. Verify the seven options, switching languages and reopening Settings.

- [x] 2.5 Move routine setting descriptions into row tooltips.
  - Acceptance: Show wrapped help after a half-second hover or on keyboard focus, without shifting rows. Keep values, errors and privacy warnings visible. Preserve control and editor behavior.

## Verification
- Row help: Built the locked Desktop binary and used `--hidden --mock` at 2400 × 1600 and 1350 × 980. Project memory showed no tooltip at 330 ms and showed one after continued hover, including over the switch. Toggling still worked. English help wrapped. Checked the directory button, agent and shell rows, Left/Right help focus and scrolling to notification permission. The cloud audio and API key warning stayed visible.
- Header and language: `cargo build --locked -p e-desktop --bin e-desktop` passed. The Windows hidden mock at 2400 × 1600 showed a single header row and seven native language names. Down and Enter switched to English, which remained selected after reopening. Escape canceled the open picker without dismissing Settings. Clicking Korean updated the page immediately and the language row stayed on one line at 1350 × 1000.
- Section headings: Rebuilt Desktop and checked General, Keyboard Shortcuts, Voice Input and Updates in the 2400 × 1600 Windows mock. Permissions and notifications and Service align with the card edge without trailing rules. Inset row dividers remain visible.
- Grouped cards: Windows `--hidden --mock` at 200% scaling, 2400 × 1600 and 1350 × 1000. Ferra General showed the same panel color on both sides, with 1 logical px rules starting at the label and ending 16 px before the card edge. After reducing icon size and spacing, General and Agents retained label alignment. In General the divider start moved from 50 to 44 logical px without changing row heights. Checked a row toggle, notification collapse and expansion, keyboard search selection, shortcut scrolling, attachment preview, and English Light layout and dismissal in the compact window.
- LAN: Windows `--hidden --fixture` in Chinese and English at 125% display scaling, including 760 × 680, 960 × 580 and 1606 × 916, up to 200% text size. Clicking the heading or pressing Enter preserved the sharing state, name and project permissions. The switch stopped sharing while collapsed. Address and password errors cleared on edit. Verified simulated pairing, code generation and hiding, visitor approval, project add/remove, disconnect/reconnect and Escape dismissal. Tab brought offscreen visitor actions into view. Fingerprints wrapped and hovering a truncated project revealed the full name and path. No live LAN service was used.
- LAN regression checks: `cargo test --locked -p e-desktop --bin e-desktop -- ui::devices:: desktop_keyboard_ownership_and_live_editing live_projects_device_entry_starts_discovery_only_in_enabled_builds` passed all four selected tests. The locked desktop build, `cargo fmt --all --check` and `cargo clippy --locked -p e-native-ui -p e-desktop --all-targets` passed. Clippy warnings were outside the changed files.
- Website: TypeScript and Vite built both HTML entries. Edge at 1606 × 916 and 1280 × 800 showed 8 px gutters on both sides of the first and last guidance rows, including when disabled. Disabled rows had no hover fill. The dialog, pane, section and nested card had no horizontal overflow. Vite warned about chunks over 500 kB.
- Windows hidden mock, 125% scaling, 1606 × 916 and 1280 × 800: opened via the gear, switched languages, navigated by mouse and arrow keys, applied a 3072-byte threshold with Enter, searched for thumbnails and a shortcut, and checked Escape clearing before dismissal. Verified voice-to-shortcut routing, the fonts disclosure, standard and compact activity previews, and reduced motion.
- Prompt guidance: first and last hover fills left a 10 physical pixel gutter on both sides at 125% scaling. Disabled rows did not highlight. The master remained usable with its children collapsed. Escape on a dirty draft opened confirmation; Escape again kept the text. The mock accepted a five-byte edit and disabled Save after applying it.
- The rebuilt fixture showed the three theme swatches, inline font and zoom samples, and in-memory attachment metadata. Toggling thumbnails, tilt and badge alignment changed the sample strip. No live credentials, downloads or server writes were exercised.
- Rechecked the restored centered dialog at both sizes in the hidden Windows mock. The workspace remained visible behind the dialog. A backdrop click dismissed a clean dialog and requested confirmation after editing the common prompt. Searching for subagent guidance opened the prompt page, and the first row retained its inset hover fill.
- Compared all nine pages with the browser reference. At 125% Windows scaling the six native agent marks and the browser marks were centered 31 physical pixels from the row edge. The label starts matched, and the 50-pixel switches ended 20 pixels inside the right edge. Toggling Pi off and back on showed the discovery note only while disabled. Switching between the three access levels showed only the selected effect.
- Updated the interaction contract and website guide. The locked desktop build, workspace formatting check, Git whitespace check and `desktop_keyboard_ownership_and_live_editing` regression test passed. Clippy passed for default members and explicitly for all e-desktop and e-native-ui targets. The scoped run reported only existing warnings in the image deck and shortcut tests.
