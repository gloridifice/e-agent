# Execution tasks

- [x] 1.1 Capture ordinary input locally and drain it through the existing Desktop driver.
  - Design: [implementation](implement.md)
  - Acceptance: New chats accept input before connection. Repeated sends preserve their own payloads and routes. One write awaits acknowledgement. Rejection and disconnect protect later drafts and cannot trigger replay.
- [x] 1.2 Show local previews and hand off to the authoritative projection.
  - Dependencies: 1.1
  - Acceptance: Immediate outgoing bubble or queue row, preparation and failure feedback, one animation, no duplicate on acknowledgement or echo. Bot receipts, attachments and citations retain their meaning.
- [x] 2.1 Verify Desktop behavior and update current documentation.
  - Dependencies: 1.2
  - Acceptance: Run focused Rust and hidden interaction checks, formatting, Clippy and Doco validation. Review the delivered interaction, presentation and storage boundaries.

## Verification

- The new-chat regression failed against 96ab0e26 at the pre-attachment editor assertion. The original code left the submitted text in the composer.
- `cargo test --locked -p e-desktop --bin e-desktop -- new_chat_captures losing_a_reply accepted_send_identifies workspace_bot_ desktop_keyboard_ownership remote_workspace_keeps desktop_workspace_trust desktop_release_reopens failed_open_can native_commands_use shared_history_takeover session_trace_v1 remote_history_stays disconnected_tab_reopens observer_retries gallery_fixture_reads quote_selected_code composer_history_preserves slash_path_sends repeated_references_and_attachment session_recovery_keeps observer_marks_live_reply`: 34 passed. The GPUI regression counted selectable user messages before attachment, after acknowledgement, and through unrelated and matching projections with identical text. It also checked route and delivery capture and serial dispatch.
- The Desktop driver test used the local session service with an unavailable agent executable. Its private acceptance identified the projected user message. The lost-reply case verified that regaining control does not send buffered prompts or overwrite the current draft.
- Windows hidden fixtures, 1500 × 1000 at 125%: in an initially empty chat, Enter cleared the first message and showed it once. The fixture rejected the second message while busy. Its failed bubble and restored draft remained after the first reply. In `sidebar-agents.json`, clicking Edit again on a rejected message removed the failed bubble and focused the restored draft. Editing the message, stopping the mock turn and clicking Send produced the revised bubble once. Successful FIFO delivery is covered by the delayed Desktop port test, not the busy fixture.
- The startup-failure, hidden Bot draft and recovery-tab tests passed three additional runs each. They wait for the projected startup failure, drain the initial draft read before editing, and check that a draft typed after sending survives closing a blocked tab. The LAN takeover and restart test reported `channel closed` once, then passed both in isolation and in the final run. The Linux/macOS-only LAN fault proxy was not run on Windows.
- `cargo fmt --all --check`, `cargo clippy --locked --all-targets -p e-desktop -p e-agent` (existing warnings), `cargo build --locked -p e-desktop --bin e-desktop`, `git diff --check` and `doco check desktop-optimistic-send` passed. Both final fixture runs stayed hidden with their original PIDs. Reviewed the updated architecture, interaction, presentation and storage contracts against the implementation.
