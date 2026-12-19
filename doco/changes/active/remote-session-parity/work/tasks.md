# Execution tasks

- [x] 1.1 Share the transcript, Markdown and tool presentation with source-aware resources.
  - Acceptance: Equivalent authorized snapshots render and copy alike in streaming, replay and history. Remote links, nested tables, images and previews never read local host paths or stale resources. Local fixtures still render and load local resources.
- [x] 1.2 Supply the host visibility hint and persist isolated visitor choices.
  - Acceptance: Inheritance, explicit show/hide, refresh, restart, forget, multiple visitors, identical IDs and old state loading work without persisting remote lists or modifying local state.
- [x] 2.1 Share the sidebar tree, header and row components and connect authorized actions.
  - Dependencies: 1.2
  - Acceptance: Compare hover/minus, tab vs hide, status/stop, keyboard, search restoration, pagination, reconnect, new session and offline states. Local order, temporary sessions, drafts and control are unchanged.
- [x] 3.1 Validate implementation and synchronize current contracts.
  - Dependencies: 1.1, 2.1
  - Acceptance: Focused regression checks and relevant format, lint and Doco checks pass. Document delivered boundaries and intentional differences.
- [ ] 3.2 Independently verify the visitor experience and local regressions.
  - Dependencies: 3.1
  - Acceptance: Independent S QA compares local and remote UI and saved state on Windows and macOS in both directions, including resource safety, no local regressions and no remote data cache. Record actual evidence and limitations; do not substitute fixtures for two real devices.

## Verification

Implementation checks on Windows, with isolated state and `--locked --offline`:

- `cargo test -p e-desktop --bin e-desktop -- remote_workspace_ remote_history_stays_on_host settings::tests:: content:: live::transcript::tests:: sidebar_ navigation_opens_ close_shortcut_ temporary_new_ slash_new_ slash_quit_ context_menu_ scrollback_ paging_ virtual_tool_ grouped_history_ gallery_ reply_images_ image_viewer_ desktop::setup:: --skip desktop_native_gallery_literal_only --skip workload_v1`: 76 passed. GPUI covered streaming and history links, nested tables, subscription replacement, mouse and keyboard actions, paging, host changes during work, tab close, search restore, new conversations and saved choices. The loopback test used one host and two isolated visitors, batched hints, remount, resource reads and a visitor driver restart. It did not use a native model or a second machine.
- Scoped `cargo test --features lan --lib` runs: `-p e-server -- host_catalog:: remote::projection:: remote_resources::` (14 passed), `-p e-client -- directory::` (4 passed), `-p e-runtime -- local_ipc::tests::` (5 passed).
- `cargo build -p e-desktop --bin e-desktop` passed. Hidden Windows `--mock` at 2400×1600, 2×: local gallery and Read Preview rendered; Ctrl+K and `表格` filtered the sidebar to one row; Enter selected it and displayed its table and chart. The window stayed hidden.
- `cargo fmt --all --check`, `git diff --check`, `cargo clippy --workspace --all-targets` (existing warnings) and `doco check remote-session-parity` passed. Updated current architecture, presentation, interaction, storage and runtime contracts.

### Independent acceptance (3.2)

Independent S QA on the in-progress Windows snapshot (patch digest prefix 712743f): 14 of 14 local rendered regions matched the 6d2df71 baseline; copy, draft, hide/restore, legacy layout, five remote GPUI cases, four link cases and one service loopback case passed. These observations do not certify later changes.

S QA reported that Desktop discarded authorized hidden history before indexing it when the host offered no model routes. The implementation now separates observation from creation and submission. `remote_workspace_hidden_history_can_open_without_model_routes` passed with a typed search, Enter to observe and a rejected create. The parent reran S's independent `independent_hidden_history_can_open_without_model_routes` in a disposable final snapshot (patch digest prefix 9d5ccb22). It passed along with six remote workspace cases and a Windows service loopback case. S's native hidden UI replay and legacy layout round-trip passed on this build; all 14 local regions matched 6d2df71 within 5/255 per channel at 2400 × 1600. Physical Windows/macOS comparisons in both directions remain outstanding.
