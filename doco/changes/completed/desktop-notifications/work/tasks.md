# Execution tasks

- [x] 1.1 Introduce desktop-only source normalization, semantic routing and bounded notification state.
  - Design: [implementation](implement.md)
  - Acceptance: Both origins share one policy; unknown transient feedback falls back safely. Verify bounded FIFO promotion, independent visible lifetimes, duplicate coalescing and scope isolation.
- [x] 1.2 Migrate desktop producers and render the common composer feedback and window stack.
  - Dependencies: 1.1
  - Acceptance: Local and service input failures preserve drafts. Contextual validation, retry, delivery state and retained failures stay available without duplicate notifications. The top banner is gone; themed cards enter at the bottom, expire individually, pause on hover and close without moving layout or focus.
- [x] 2.1 Verify the delivered behavior and synchronize current documents.
  - Dependencies: 1.2
  - Acceptance: Review native hidden interaction evidence at normal and small window sizes, run relevant Rust and Doco checks, confirm no server/headless coupling and update current architecture and presentation contracts.

## Verification

- Passed: the `e-desktop` binary tests filtered by `notifications::tests`, `live::tests` (excluding the native gallery cases and LAN scenario), `slash_quit`, and `remote_workspace_keeps_colliding_local_session_and_never_expands_upload_paths` (13 tests). The desktop IPC test checks an unclassified private reply, a rejected input and distinct retained diagnostics. Reintroducing the old duplicate failure emission made that test fail on `Worker failed`; restoring the fix passed.
- Passed: locked Desktop build, workspace `cargo fmt --all --check`, workspace `cargo clippy --locked --workspace --all-targets`, acceptance-feature `cargo clippy --locked -p e-desktop --all-targets --features acceptance`, `git diff --check`, and `doco check desktop-notifications`. Clippy reported existing warnings outside Desktop. Only Desktop source and Doco documents changed.
- Passed: hidden native Windows keyboard and pointer checks at 2400×1600 and 1120×760 physical pixels, scale 2. The isolated live client and sibling service rejected a side question without an attached agent, kept the draft editable, and showed only one composer error. A fixture checked local command validation and tab isolation. An induced local preference write failure produced one toast without changing the preference. Synthetic dictation used the original recognition on failure, expired its warning, and did not clear a newer validation message.
- Passed: a disposable fixture emitter fed the Desktop event boundary with both sources and all four severity levels. Native screenshots and input confirmed bottom ordering, duplicate count and background title, unchanged active chat and typing after Close, per-card expiry, hover pause, FIFO promotion and overflow. At minimum size and with reduced motion, long messages did not cover Close, and Settings showed one card while leaving its controls reachable. The emitter is not in the delivered source. Each scenario ended with hidden-window status checked and the child closed.
- Review: routed the concurrent LAN sharing errors through the same policy and preserved the ACP acceptance fields. A workspace trust regression reproduced a stale decision warning after the next submission was accepted and passed after the fix. Restored notification assertions for temporary dictation and terminal closure. On master baseline 8c7af97, 19 scoped Desktop tests, `cargo fmt --all --check` and `cargo clippy --locked -p e-desktop --all-targets --features acceptance` passed with pre-existing server warnings.
- Native screenshots are local verification artifacts, outside version control. No hosted providers, physical microphone, macOS, or two-device LAN testing.
