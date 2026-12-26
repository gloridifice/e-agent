# Execution tasks

- [x] 1.1 Connect catalog, project and tab lifecycle
  - Design: [implementation](implement.md)
  - Acceptance: Add/hide/show opens one identity; no data loss, duplicate rows or remote controls.

- [x] 2.1 Build native profile and Bot presentation
  - Design: [implementation](implement.md)
  - Dependencies: 1.1
  - Acceptance: Change appearance, memory and allowed routes; switching themes retains the avatar.

- [x] 2.2 Show Bot Steering as unread until its own confirmed user echo
  - Design: [implementation](implement.md)
  - Acceptance: Verify [Bot receipts](../../../../specs/presentation.md#native-desktop-workspace) through busy sends, edits, withdrawal, identical submissions, failed or unknown delivery, old output, confirmed entry, rapid replies and new streamed text. Check Pi and Codex evidence, layout, idle sends and isolation from ordinary queues.
  - Verification: `cargo test -p e-desktop --bin e-desktop --features acceptance -- workspace_bot` covered identity, timing, old and coalesced output, editing, withdrawal, failure, uncertainty, replay and attachment-only fallback. `pi_shared -- steering`, `codex_native -- shared-steering` and Codex `dispatch_native` passed. After the Desktop acceptance runner's `build` and `doctor` checks, hidden Windows Desktop runs with installed Pi and Codex and isolated loopback inference verified idle and busy receipts, unchanged bubble positions and first-reply dismissal. For two identical sends, both request and SQLite history counts advanced from zero to one to two. Pi also verified edit, withdrawal, Esc, AfterTurn and the ordinary chat strip. No hosted inference or live disconnect was tested.

- [ ] 3.1 Integrate chat, status and assigned session actions
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: Open real task sessions; preserve confirmation, follow-up and stop behavior.

- [ ] 4.1 Verify delivery and synchronize current contracts
  - Design: [implementation](implement.md)
  - Dependencies: 3.1
  - Acceptance: Check e-desktop, isolated fixtures and hidden UI flows for menu, persistence, worktree, profiles, switching, status, tasks and motion in light/dark; verify ordinary sessions. Update interaction-and-sessions. Integration owner coordinates native end-to-end checks.

- [ ] 5.1 Independently accept inline session links and guarded controls
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: Check repeated and queued references among replies, live and historical navigation, latest status and route after switches, disabled and controlled stops, scroll anchoring and legacy profile links across restart. Check that a draft holds off a Bot continuation, clearing it allows idle reuse with the tab open, and local control remains intact. Review both themes and narrow panes.

- [x] 6.3 Limit the chat tail to the Bot's own activity
  - Design: [implementation](implement.md)
  - Acceptance: With an independent assignment running, verify the sidebar badge and card remain visible, the idle tail takes no space, and the Bot's own work shows both badges.
  - Verification: With the pending sidebar aggregation and floating header temporarily applied, hidden Windows fixtures (2400 × 1600, 2×) showed sidebar-only activity for idle and unread Bots with an active assignment. Thinking and tool use showed both badges. The card matched across short views. In a long transcript the idle footer matched the no-assignment control pixel for pixel. The earlier 6.1 assignment-only tail expectation is superseded.

- [x] 6.1 Keep Bot activity visible at the scrollable conversation tail
  - Design: [implementation](implement.md)
  - Acceptance: Check the [Bot tail](../../../../specs/presentation.md#native-desktop-workspace) across short, empty, virtualized and narrow views, streamed output, tools, independent assignments and ordinary conversations.

- [x] 6.2 Protect local draft presence under backpressure
  - Design: [implementation](implement.md)
  - Acceptance: Prove that pending and cleared states reach the local subscription in order despite queue saturation, without replay into another control generation.

- [ ] 7.2 Synchronize Bot status and edit prompt modules
  - Acceptance: Check visible and unseen completion, ongoing assignment work, editing both scopes, preview and reset. Verify the native UI and update the current contracts.

- [x] 7.1 Start newly created independent Bot targets in project history
  - Design: [implementation](implement.md)
  - Acceptance: Preserve existing and ordinary sessions, card navigation and explicit restores across refresh, follow-up and restart. Keep hidden hints and visitor overrides.

## Verification

Verification (7.1): `cargo test --locked -p e-agent-store --features host storage::tests::bot` passed 14 tests, including legacy follow-up and origin lookup beyond the recent list. Nine scoped Desktop tests passed (`workspace_bot`, `remote_workspace_sidebar_inherits`, `remote_workspace_hidden_history`, `close_shortcut_keeps`), including catalog insertion before any Bot snapshot. Two scoped `e-server --features lan --lib` tests passed for control and stale stops. Both isolated `e-agent --test codex_native` scenarios (`workspace-bot`, `workspace-bot-pi`) passed. Scoped rustfmt and diff checks passed.

Windows hidden fixtures (2400 × 1600 at 2×, private state): observed the initial Bot work indicator and card, ordinary and pre-existing rows but no new target row. Found the target by search and project history. Opened the card, returned to the Bot and stopped the controlled assignment without navigating. Restarted after closing the target tab and separately after restoring with history Plus; both kept the row visible without opening a tab. Checked failure and blocked indicators and opened a pending decision. Final status checks confirmed the hidden child PIDs. These were separate UI and service checks, not a hosted model or physical LAN run.
Verification (5.1, private draft gate): `workspace_bot_clear_releases_only_the_restored_checkpoint_before_idle` first failed with an idle signal and the old file still present. The GPUI test now reopens a real temporary draft store, closes and reopens the tab, clears the editor without sending, and verifies the target lease's `has_private_checkpoint()` result. It also covers the last attachment, a new edit before acknowledgement, another client, damaged or replaced files and an unavailable attachment. The test passed in the 13-test Desktop selection and three isolated repeats. `e-server --features lan` passed `assignment_respects_remote_control_reconnect_and_new_local_input` and the stale stop test. Both `codex_native` synthetic service scenarios (`workspace-bot`, `workspace-bot-pi`) passed with a private copy of the service outside Cargo's development directory. These are separate Desktop/storage and service checks, not a single live Desktop-to-Bot acceptance run.

Verification (6.2): `cargo test --locked -p e-desktop --bin e-desktop -- workspace_bot native_commands_use_the_advertising_pi_binding observer_retries_takeover virtual_tool_tail_keeps_preview_while_responding scrollback_keeps_the_visible_tool --test-threads=1` passed seven tests. With a full subscription inbox the previous loopback timed out waiting for the pending bit. Under the same pressure, rapid changes now delivered true and then false on generation 7. Reconnect and control reacquisition rejected writes from retired senders and delivered current input on generations 9 and 11. The GPUI test kept the outer inbox full through takeover, title refresh and draft deletion. The same test binary passed three further session trace, takeover and stale-decision checks. All used synthetic data or local loopback.

Verification (6.1): `cargo build --locked -p e-desktop --bin e-desktop --config 'profile.dev.package.e-runtime.codegen-units=239'` passed. The per-command option separated this checkout's runtime from incompatible shared build artifacts. Windows hidden fixtures at 2× retained the same hidden PID through each check. At 2400 × 1600 the gaps from the last card to the indicator and from the indicator to the composer changed from 7/35 to 85/16 physical pixels in the virtual list. At 1300 × 1220 they measured 85/16 in the virtual list and 113/16 in a short chat. Scrolling away removed the tail from view; clicking the return arrow restored it. Checked an empty chat, thinking, tool use, an answer with response text disabled, sending and settlement, ordinary response text, failures and approvals. A running independent assignment kept the tools badge until card Stop; another owner, superseded work and later manual work did not. The inactive hidden window does not establish foreground animation timing.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- workspace_bot native_commands_use_the_advertising_pi_binding shared_history_takeover` passed four isolated tests. The local driver sent both pending and cleared assignment input with the live control generation and no composer text. Existing draft, catalog, scoped stop and takeover checks passed. Multi-phase visual verification remains open for independent acceptance.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- content::links:: workspace_bot native_commands_use_the_advertising_pi_binding reply_images_read_the_current_file_when_history_scrolls_into_view --test-threads=1` passed 18 tests. The hide test reopened private draft storage and read back the unsent text both with the tab open and after closing it first. Before the fix, hiding a closed tab left the older draft on disk. The IPC loopback delivered a scoped stop on the original binding and refused the same queued click locally after reconnect with a new control generation. Before the client fence, the stale request reached the new controller.

Verification: `cargo check --locked -p e-desktop --bin e-desktop`, `cargo build --locked -p e-desktop --bin e-desktop` and `cargo clippy --locked -p e-desktop --bin e-desktop --no-deps --message-format short` passed. The first combined check/build timed out; separate runs passed.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- workspace_bot fixture_preferences_are_exact shared_history_takeover_and_rejection_without_native_activation close_shortcut_keeps_work_running remote_workspace_keeps_colliding_local_session` passed (6 tests). The isolated service test created a Bot, checked exclusion from ordinary history, attached by saved ID and hid it. The GPUI test retained the live subscription and unsent draft across hide, a late status, catalog refresh and restore.

Verification: Windows hidden controller, 2400 × 1600 at 2×, private configuration and layout. In `--mock`, right-clicked a local project, added a Bot, opened profile from the name and appearance from the avatar, changed name/shape/color, added a pinned fact, saved and reopened a Codex route with effort and note, and inspected simulated progress and reply. In a disposable `--fixture` with a running assignment, checked Dark and Light (reduced motion) screenshots, followed the card into the ordinary target, stopped the simulated task, hid the Bot and restored the same row, transcript and stopped card. Status reported the same hidden PID before shutdown. No provider was contacted. Updated the [interaction contract](../../../../specs/interaction-and-sessions.md#workspace-bots). Scoped rustfmt and `git diff --check` passed.

Verification (before the inline-card revision): independent hidden Desktop fixtures checked the former footer and draft restoration. The earlier expectations for read-only stop navigation and visible receipts are superseded. Independent Codex and Pi service loopbacks passed. The Codex target refused the wrong task and stale control generation before accepting the matching stop. The service regression preserved both unrelated queued prompts. No hosted provider was contacted.

Remaining end-to-end coverage (3.1, 4.1): live Desktop follow-up, approval and failure flows across restart, linked-worktree switching and animation timing. Fixture edits are in-memory and do not establish service persistence. Keep this change active.
