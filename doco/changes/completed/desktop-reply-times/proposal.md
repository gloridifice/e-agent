<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-26T10:19:13Z completed-at=2026-12-26T11:10:18Z archived-at=- -->
# desktop-reply-times

## Purpose
Desktop only timestamps a final reply at step settlement. Replies before tools, interrupted text and reopened messages need their own reliable times.

## Scope and acceptance
Show each reply’s service-observed completion or interruption time beside Copy in local 24-hour HH:mm. Preserve times through live replay and saved history, including remote history. Leave streaming text and old records without evidence unstamped. Keep interrupted fragments display-only, out of successful replies, exports and model context. Keep existing unread, copy, tool timing and reasoning behavior. Migrate storage without inventing dates and version the shared history protocol. Verify projection, persistence, replay and desktop presentation.

## Result
Desktop displays the service observation in local HH:mm beside Copy for each finished or interrupted reply. Stored timestamps survive reopen. Interrupted fragments remain display-only, and legacy records are not backdated. Storage advances to v26, local IPC to 60 and LAN sessions to e-remote/10.

Verification: 51 scoped Rust tests passed covering client projection, desktop transcripts, server persistence, remote projection, storage upgrades and context selection. The Codex shared-preview fixture checked that reconnect and saved history agree on the timestamp. Windows offline Pi acceptance passed chat/reopen, tools and interruption with visual review. The disposable loopback model emitted text before a read and streamed an incomplete reply before Escape.
