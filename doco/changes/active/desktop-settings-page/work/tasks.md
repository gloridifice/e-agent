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

- [x] 2.6 Align the LAN dialog with the compact Settings layout.
  - Acceptance: Share header, icon, label, inset divider, field and row help components. Keep device states, safety notices, field feedback and fingerprint details visible. Exercise discovery, pairing, sharing, project disclosure and visitor actions with the offline fixture, including keyboard and compact layouts.

- [x] 2.7 Move the sharing explanation to row help and group pairing-code controls.
  - Acceptance: Hover and keyboard focus expose the complete explanation. Disclosure and sharing remain independent. Keep the private-sharing countdown visible, group copy and hide with the code, and preserve expiry, masking and consent behavior.

- [x] 2.8 Keep LAN projects on one line.
  - Acceptance: Place the smaller path after the project name in shared and remote lists. Preserve the name and action space, ellipsize long text and reveal the complete path on hover.

- [x] 2.9 Tighten shared settings and LAN cards.
  - Acceptance: At default scale ordinary rows use 32 px of content and 4 px above and below. Preserve control dimensions, wrapping, disclosure and scrolling. Verify divider spacing in the native demo.

- [x] 2.10 Remove redundant controls from the first General card.
  - Acceptance: Show switch state without duplicate text and the threshold only in its editor. Commit valid edits on Enter or blur, keep validation visible, and show directory reset only for a custom path.

- [x] 2.11 Mirror native cards in the standalone website reference.
  - Acceptance: Provide editable HTML style values, reproduce General and LAN with the shared compact layout, preserve the settings preview and keep simulations local. Compare native and browser captures and check compact sizing.

- [x] 2.12 Apply the reviewed website controls to native Settings and LAN.
  - Acceptance: Match the shared card and switch treatment, permission segments, Shell selector, prompt spacing and shortcut layout. Check keyboard and pointer interactions, responsive sizing and offline sharing.

## Verification
- Native styling: Compared the Windows hidden mock at 2400 × 1600 (2×) with the standalone reference. Measured both search fields at the same vertical position and 28 logical pixels high, keycaps at 24 pixels and symmetric shortcut dividers inset 12 pixels. Switched permissions, checked the off track appearance, selected Custom shell with the mouse, switched to WSL with the keyboard, and reviewed the stacked prompt editors and activity preview. In Shortcuts, opened More, added F2 to the draft and filtered `close_tab`; the long Chinese label fit at both 2400 × 1600 and 1250 × 930. In an offline device fixture, dismissed the visitor prompt, toggled sharing and checked the long project path and compact layout at 1120 × 840. No live network or terminal launch was involved. The locked desktop build, workspace formatting, Clippy for the default members and both UI packages (existing warnings), and four scoped tests for keyboard ownership, voice settings, language support and LAN sharing passed.
- Standalone reference: The website production build passed. In Edge at 1200 × 800 the General dialog measured 900 × 700, with a 652 px first card and 41 px divider spacing matching the native mock. Checked the nine settings pages, LAN scenes, compact layouts at 625 and 390 px wide, and keyboard search, validation, switches, disclosure, tooltips, simulated pairing and visitor decisions. This is a visual reference, not a service or OS integration test.
- General card: In the hidden Windows mock, Enter saved 3072, clicking outside saved 8192 and Tab navigation saved 0. Each value survived reopening Settings. Text and negative values showed an error and did not replace the last valid value. Restoring a custom directory hid the reset action. Checked the layout at 2400 × 1600 and 1250 × 930. Native window deactivation was not exercised. The locked build, scoped formatting and three selected tests passed.
- Card density: At 2× scale, divider spacing in General and shared projects fell from 98 to 82 physical pixels (49 to 41 logical pixels). Shortcut rows measured 41 logical pixels and scrolled normally. Checked the toggle change and stacked fields at 1250 × 930. The locked Desktop build, scoped formatting and four selected tests passed.
- Single-line LAN projects: The locked Desktop build and scoped formatting passed. In the hidden device fixture at 2400 × 1600 and 1120 × 840, names and paths stayed on one line. The full path appeared on hover, a long name and path elided independently, and toggling a shared project and adding a remote project both worked.
- Sharing and pairing: In the offline Windows device fixture the parent explanation appeared after continued hover and on keyboard focus. Enter collapsed the row without starting sharing. The code field showed two four-digit groups and copied eight digits to the fixture’s private clipboard. Hiding the code retained the countdown; generating again reset it. Verified masked custom input, validation and no password display after submission. Checked Chinese and English at 2400 × 1600 and compact layouts. Did not run a full five-minute expiry cycle.
- Compact LAN checks: `cargo test --locked -p e-desktop --bin e-desktop -- ui::devices:: visitor_review_ desktop_keyboard_ownership_and_live_editing live_projects_device_entry_starts_discovery_only_in_enabled_builds` passed all seven selected tests. `cargo fmt --all --check` and `git diff --check` passed. Scoped Clippy reported 13 warnings, all outside the modified files, and no errors.
- `cargo build --locked -p e-desktop --bin e-desktop` passed. The rebuilt offline fixture showed aligned, wrapping fingerprints at 1120 × 840. At 1200 × 960 the code action kept its intrinsic width, Page Down revealed all three projects, and long paths truncated without covering the switches. The visitor approval warning and project access scope remained inline.
- Compact LAN dialog: In the Windows hidden device fixture at 200% scale, the Settings and pairing lock icons had identical rendered pixels. The first divider on General, Connect and the pairing form spanned the same columns (836–2019 at 2400 × 1600). Checked Chinese and English at normal and compact sizes down to 1120 × 820. Exercised manual address validation, simulated pairing, project add/remove, host disclosure, visitor approval and the blocklist. Tab showed the remember-device tooltip, Enter toggled it and Shift+Tab returned to password entry. No live network was used.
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
