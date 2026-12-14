# Execution tasks

- [x] 1.1 Publish conversation-scoped snapshots and durable local metadata.
  - Design: [implementation](implement.md)
  - Acceptance: Replay and reopened history resolve the captured output, the IPC result omits it, and deletion removes it. Old histories migrate.
- [x] 1.2 Integrate on-demand desktop and terminal previews.
  - Acceptance: Tool labels preserve filenames, inactive previews do not retain bodies, and the clients do not read new workspace contents instead of snapshots.
- [ ] 2.1 Verify the isolated applications and synchronize contracts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Focused checks, formatting and Clippy pass; existing service and database are not used.

## Verification
`cargo test --locked -p e-server --lib storage::tests::` passed five storage cases. `cargo test --locked -p e-agent --test codex_native -- shared-preview` passed the isolated live, replay, local reopen and delete fixture. `cargo test --locked -p e-agent --test antigravity_native -- shared` exercised pending work on reconnect. Scoped `tool_snapshot` runtime and TUI tests, desktop `snapshot`, CLI saved-history regression and server `output_larger_than_an_ipc_frame_stays_on_disk` passed. Workspace formatting and all-target Clippy passed with warnings. An isolated Windows desktop and sibling service launched on a temporary state root. GPUI's `Window::use_keyed_state` retains state only across consecutive draws; terminal snapshot completions bypass the preview cache. Manual interaction and resident memory measurements remain unverified. Reads are chunked but decode a whole bounded blob; viewport paging is deferred.
