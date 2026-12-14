# Execution tasks

- [x] 1.1 Set up the private native executable and submodule.
  - Acceptance: Cargo resolves the kit and the default package stays unchanged.
- [x] 2.1 Implement service and fixture drivers.
  - Dependencies: 1.1
  - Acceptance: Isolated fixture mode, IPC subscription, history, commands, controller status and errors reach the UI without blocking render.
- [x] 2.2 Implement native workspace and session presentation.
  - Dependencies: 1.1
  - Acceptance: Project and session actions, drag, split, layout recovery, per-tab previews, composer scrolling, title bar and motion match the approved interactions.
- [x] 3.1 Verify delivery and update current documents.
  - Dependencies: 2.1, 2.2
  - Acceptance: Record scoped tests, Windows checks, formatting and lint; document build and runtime boundaries.

- [x] 4.1 Refine desktop response chrome, selection feedback and the Windows app icon.
  - Acceptance: Tighten project spacing, remove reply headings, retain only the Bark copy action, and use the e logo in Windows. Animate sidebar and tab selection, tab lifecycle, hover, tool underline, Preview changes, thinking disclosure, copy feedback, send/stop and status. Honor reduced motion and immediate input. Show a short, rounded Umber grip between docks and highlight just that grip on hover while keeping the full drag target.

- [x] 4.2 Replace the group drag button with a rounded stroke along the dock’s top-right corner.
  - Acceptance: The middle 70 degrees of the corner carry a subdued, centered, round-ended stroke that thickens symmetrically and highlights on hover and drag. Keep the menu accessible, group movement unchanged and reduced motion supported.

- [x] 4.3 Refine menu typography and the group handle.
  - Acceptance: Align actions on the left and monospace shortcuts on the right. Keep the 70-degree handle centered and soften the resting color without muting hover feedback.

- [x] 4.4 Unify desktop handle feedback.
  - Acceptance: Use a centered 64-degree arc and 48 px bars with subdued Umber at rest, color-only hover and symmetric thickening only while held. Preserve full drag targets, cancellation and reduced motion, including collapsed and expanded Preview.

- [x] 4.5 Document the desktop visual language and align the project tree.
  - Acceptance: A single desktop style guide covers visual priorities and handle conventions. The branch guide shares its disclosure icon’s centerline without shifting session rows or their selection marker.

- [x] 4.6 Refine project and conversation spacing.
  - Acceptance: Keep only the e mark in the project tab. Align dock actions with the project action column, tighten the search gap, balance the composer toolbar insets and leave space beside split Preview. Keep menus and drag handles independently usable.

- [x] 4.7 Settle conversations from the project tree and show elapsed work.
  - Acceptance: Hover replaces elapsed work with a minus action without shifting titles. Settling closes the tab and hides the row without deleting history or interrupting work. Search restores settled sessions, including after restart. A newly blocked background turn returns to the tree without stealing focus. Ordinary tab close stays separate.

- [x] 4.8 Animate an accepted local message from the composer into the transcript.
  - Acceptance: The bubble travels the full distance, narrows to its measured right-aligned size and eases to rest within 420 ms. Keep the composer in flow and follow scrolling. Do not replay on history, tab changes, rejection or reduced motion.

- [x] 4.9 Replace the long send animation with a short rise and fade.
  - Acceptance: Start 32 logical pixels below the final position at zero opacity. Reach full opacity and the final position together in 200 ms, without resizing or reshaping the bubble.

- [x] 4.10 Keep Preview drags continuous across the content and fade live text batches.
  - Acceptance: Reversing a drag or starting a rightward drag over Preview must not turn a resize into a click. Keep the 360 px chat minimum, fold below 160 px and retain click, cancel and responsive behavior. Fade newly arriving reply, thinking and tool text over 120 ms with roughly 30 Hz updates. Existing text, history, tab restoration, Preview and user bubbles must not replay the effect. Respect reduced motion.

- [x] 4.11 Align the icon-only Settings button with the left dock edge.
  - Acceptance: Keep Settings accessible by gear and shortcut, with the other title-bar menus intact.

- [x] 4.12 Follow live output and ease the working indicator. Anchor composer menus above their controls.
  - Acceptance: Scrolling away suspends following. Model and effort menus align left and adjust only for limited space.
- [x] 4.13 Initialize Preview without sliding and select new live content.
  - Acceptance: Show the selected tool with a subtle rounded fill, keep explicit collapse, and do not replay history as new output. Assistant answers must never enter Preview through clicks, restored selections or live updates.
- [x] 4.14 Render richer Markdown in replies and thinking Preview.
  - Acceptance: Borderless blocks show a language and code-only copy action, syntax colors, native formulas and fading full link destinations. Keep original message copy intact.

- [x] 4.15 Match Markdown tables to Ferra, put Umber copy actions below tables and code, and give the dock corner a hand cursor.
  - Acceptance: Keep the block actions left-aligned and separate from whole-reply copy. The corner takes precedence over the adjacent splitter where they overlap.

- [x] 4.16 Use open and closed hand cursors on tabs and dock arcs.
  - Acceptance: Press closes the hand before movement. Dragging beyond the source preserves the closed hand. Release and Escape restore the cursor at the pointer. Exclude tab close buttons and resize grips.

- [x] 4.17 Render thinking as a compact tool-style row with Preview-only details and soften the selected activity background to Umber.
  - Acceptance: Thinking and tools share the same selection treatment and click behavior. No arrow or inline disclosure remains; the full reasoning is accessible in Preview.

- [x] 4.18 Move Markdown block copy actions to the upper right and limit the tab hand cursor to dragging.
  - Acceptance: Only the hovered table, code block or display formula reveals its Umber action. Tabs keep the arrow until movement crosses the drag threshold. Dock arcs retain their open and closed hands.

## 5. Option popups, project history, composer and Preview

- [x] 5.1 Share one reusable yummy-gpui options popup across desktop menus and candidates.
  - Acceptance: Align sparse icon, name and right-aligned shortcut columns, omit unused columns and use icons selectively. Preserve anchors, edge avoidance, keyboard navigation, dismissal and reduced motion.
- [x] 5.2 Add project hiding, recovery and confirmed application-history deletion.
  - Acceptance: The project add button appears on row hover without moving the label. Right-click does not switch sessions. Restore hidden projects from the project dock, search or explicit re-add. Confirm the directory before deletion. Never delete working files, other worktrees or provider-owned history. Refuse busy or unsafe deletion and verify against disposable data only.
- [x] 5.3 Add command, skill and path completion to the native composer.
  - Acceptance: Show candidates without submitting. Support keyboard and pointer selection, cancellation, preserving surrounding text, atomic skill/path tokens, bounded background project search and explicit directory descent. Stale results never replace another draft.
- [x] 5.4 Connect desktop and native commands and skills to the correct owners.
  - Acceptance: Expose desktop-supported actions and current binding capabilities, accept both skill forms and accompanying text, show compact skill identity and preserve failed drafts. Do not silently downgrade an unsupported invocation to a prompt.
- [x] 5.5 Improve structured tool Preview.
  - Acceptance: Use Ferra syntax colors and 1.25 line spacing for tool arguments, JSON, terminal output, source and diffs. Preserve on-demand snapshots, original copy, line numbers and normal Markdown leading.

## 6. Markdown graphics

- [x] 6.1 Preserve display equations across Markdown block boundaries and align inline math to the surrounding text baseline.
  - Acceptance: Render the multiline boxed Kajiya equation including its standalone equals sign. Short symbols and subscripts sit alongside prose without changing code spans.
- [x] 6.2 Render fenced Mermaid diagrams locally.
  - Acceptance: Flowcharts and sequence diagrams render in Markdown without a browser or external resources. Preserve source copy and fall back to source on errors.

## 7. Title menus

- [x] 7.1 Switch between open title menus on pointer movement.
  - Acceptance: Hover alone never opens an inactive bar. Include Settings, retain the active highlight, switch without replaying the opening animation and leave unrelated popups alone. Dismissal ends the interaction.

## 8. Project branch status

- [x] 8.1 Show local Git branch and upstream divergence beside project names.
  - Acceptance: Show a muted branch, red behind count then cyan ahead count, omit zeros and replace the status with the add button on hover. Never fetch or block the UI while resolving status.

## Verification
Verification: On Windows, `cargo build --locked -p e-agent -p e-desktop --bin e-server --bin e-desktop` produced sibling executables with `CARGO_PROFILE_DEV_DEBUG=0`. Locked metadata retained `e-agent` as the sole default member. `git submodule status` reported yummy-gpui at f9264763.

- `cargo test --locked -p e-desktop`: 10 passed, including dock invariants, patch projection, shared history, controller takeover, stale approvals and cursor reconnect. `cargo test --locked -p e-server --test architecture`: 12 passed. `cargo test --locked -p e-server --lib storage::tests`: 5 passed, including global and scoped history paging.
- `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets` and `git diff --check` passed. Other crates still emit lint warnings. The [package verifier](../../../../../tools/verify-crate-packages.mjs) run with Node and `--allow-dirty` built the four publishable archives, installed the packaged CLI and ran both help commands. Cargo reported yanked versions in the lockfile.
- Exercised `--mock` and `--fixture` in native windows at 200% DPI. Checked the leading Settings control, cross-project filtering and clearing, Enter submission, background unread and viewed state, approval controls, tab and group drag, split, fold, Preview collapse and pull-back, history scrolling past the composer, reduced motion and restoration from saved state. Inspected native captures against the HTML reference.
- Used temporary state, config and Pi home with the installed Pi CLI and a loopback SSE provider. Observed real service requests, streamed replies, restoration after restart and an interrupted request. An invalid state path surfaced the underlying error without switching to fixtures.
- 4.1: Rebuilt on Windows and repeated desktop tests, formatting and desktop all-target Clippy. Inspected both the extracted executable icon and the GPUI window class icon. Tested the mock UI with pointer and keyboard input, including tab changes, cross-project selection, thinking disclosure, tool and source switches, copy confirmation, sending, reduced motion and divider dragging. Captured the divider at rest and on hover: only the short grip changed color.
- 4.2: Verified the centered 60-degree arc on Windows at rest, on hover, during a group drag and after Escape. Checked the menu separately from the drag target. Six layout tests, desktop formatting and scoped Clippy passed.
- 4.3: Checked Windows captures of the View and Help menus, the search hint, and the 70-degree handle at rest and on hover. The desktop build, formatting and scoped Clippy passed.
- 4.4: Checked native Windows captures of the corner, splitter, collapsed dock and both Preview states. At 200% DPI both straight handles measured 6 physical pixels on hover and 10 while held. Verified drag from outside the visible bar, fold and Preview restoration and Escape. Six layout tests, scoped Clippy and formatting passed.
- 4.5: Checked all new guide links and anchors. On a 200% Windows display, all three fixture projects had matching chevron and guide centerlines. After folding, reopening and switching rows, the marker stayed at the session inset. The desktop build, formatting and scoped Clippy passed.
- 4.6: Windows mock captures at 200% showed the dock menu, folder and new-session actions on one centerline. Checked search and composer spacing, the model menu, split Preview spacing during resize and full-width Preview. Opened the dock menu and separately exercised corner hover, group drag and Escape. Desktop build, formatting, scoped Clippy and six layout tests passed.
- 4.7: On Windows, observed the fixture timer advance and measured matching title bounds before and during hover. Settled active and background tabs, restarted with no open tabs, recovered a hidden conversation through search, and changed a watched fixture to blocked across restart. The blocked row returned without replacing the selected conversation. Checked completion while hidden and reduced motion. All ten desktop tests, desktop build and scoped Clippy passed.
- 4.8: Inspected timed Windows captures of Enter and send-button submissions, including a full-height first send, existing transcript, wrapped text, identical consecutive prompts, rejection, switching away and back, and reduced motion. A separate live run through the local service and Pi with a loopback SSE provider showed the moving bubble and streamed reply. All ten desktop tests, formatting and desktop all-target Clippy passed.
- 4.9: Timed Windows fixture captures of first and subsequent sends showed the bubble rising and fading in with fixed horizontal bounds. The 216 ms and 280 ms samples matched at rest. Desktop formatting, all-target Clippy and ten tests passed.
- 4.10: Reproduced a rightward drag over the occluding Preview being treated as a click. Windows captures verified reversal, a second rightward drag, release without an intervening move, folding across the 160 px threshold, restoration, Escape and click toggling. Timed Pi loopback captures showed appended reasoning, tool labels and Markdown fading while earlier text stayed steady. Checked reduced motion in the fixture. The build, formatting, scoped all-target Clippy and ten desktop tests passed, including history versus live transcript delivery.
- 4.11: Clicked the leading gear in the Windows mock window and inspected the open Settings menu, left inset and remaining menu labels. The Ctrl+, binding is unchanged. All 27 scoped tests, workspace formatting and Clippy passed with existing warnings.
- 4.12–4.14: Windows captures of a 50-paragraph Pi loopback response showed the working row following output, a stable reading position after scrolling up and resumed following at the bottom. Preview advanced from thinking to a file read and retained it through answer completion. Restoring a saved answer selection fell back to the last tool; clicking answer text and whitespace left Preview unchanged. Checked both picker anchors, rounded tool selection, syntax colors, block copy feedback, the link destination and inline and display math. Eleven desktop and twelve architecture tests passed, along with formatting and Clippy (existing warnings outside the desktop).
- 4.15: Windows fixture captures showed the rounded table header, row hover, left-aligned actions and corner hover. Clipboard checks passed for code and table Markdown in both chat and Preview. The Windows session kept the system pointer stationary, so the OS cursor shape was not visually verified.
- 4.16: Queried the native Windows cursor during fixture interactions. The arc, session tab and project tab shared one open hand and a distinct closed hand on press and after moving away. Escape over content restored the arrow; releasing over the project tab restored the open hand. Tab close kept the system pointer.
- 4.17: Windows fixture captures showed the same compact row and subdued selection for thinking and file reads. Switching between them and double-clicking thinking left the transcript layout unchanged and displayed the full reasoning in Preview. Desktop formatting, Clippy and twelve tests passed.
- 4.18: Windows captures showed only the hovered block icon changing and identical pixels after leaving. Checked the clipboard for a table in chat and Preview, Rust code and two display formulas. Native cursor queries confirmed the arrow on tab hover and press, a closed hand during movement, and no change to the dock arc.
- 5.1: Tested the shared popup in Windows title, dock, project, model, effort, search, rename and composer menus. Verified keyboard navigation, pointer selection, reduced motion, picker placement and text selection across cut and paste. The library's long-list test selected the last item at a window edge and dismissed outside. Library formatting, strict Clippy, UI tests and example builds passed at `59782c7`.
- 5.2: Verified project hover, hidden-list and search recovery, restart, cancellation by default, draft refusal and deletion in disposable state. After closing an isolated live Pi tab and confirming its directory, the SQLite conversation count fell from one to zero. The workspace marker and Pi session file remained. Storage tests covered locks, unresolved tasks, draft checkpoints, unsafe paths, retry, nested directories, attachments, snapshots and cross-worktree delegation.
- 5.3–5.4: Checked pointer, arrows, Tab, Enter, Escape, separate drafts and atomic deletion in native windows. The real service and Pi CLI sent both skill forms with arguments to an isolated loopback model. The injected marker reached the model and the compact bubbles retained the message. Checked catalog reload, model selection, last-answer copy, an unknown command retaining its draft, fuzzy file search, directory descent and exact Chinese and quoted space-containing paths on the wire.
- 5.5: Inspected JSON, ANSI, Rust, diff and source views next to normal thinking text. Clipboard content matched the original JSON. A loopback tool turn captured two snapshot blobs and showed numbered Rust source after the assistant reply. Desktop tests (21), storage tests (8), architecture tests (12), workspace formatting, strict desktop Clippy and workspace Clippy passed. Other crates still emit existing warnings.
- 6.1–6.2: A Windows fixture reproduced the boxed Kajiya equation with a standalone equals sign. Verified the complete display, inline letters and subscripts alongside Chinese text and inline code, a Chinese flowchart, a sequence diagram and malformed Mermaid fallback. The diagram hover action copied the exact source without fences. All 22 desktop tests, workspace formatting and strict desktop Clippy passed.
- 7.1: Windows fixture captures verified idle hover, switching across all five titles, retained highlight off the bar, dismissal by repeat click, Escape, outside click and search selection, and an unaffected model picker.
- 8.1: Used disposable Git repositories with diverged (two behind, three ahead), ahead-only, behind-only and synchronized branches alongside a non-repository directory. Confirmed the branch, arrow and count baselines against the title in a magnified Windows capture. Checked hover replacement and new-session creation.
- Not exercised: physical IME composition, paid inference, end-to-end sessions with the other native agents, non-Windows desktop builds or hosted CI. Non-binary decisions still require terminal takeover.
