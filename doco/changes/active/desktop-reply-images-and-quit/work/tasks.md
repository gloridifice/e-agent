# Execution tasks

- [x] 1.1 Scope Markdown image guidance to desktop parent launches.
  - Design: [implementation](implement.md)
  - Acceptance: The controlling desktop receives both chart and image guidance. Terminal and observer attachments do not opt a terminal controller in.

- [x] 1.2 Render completed assistant images and linked previews on demand.
  - Acceptance: Local files load in live and restored answers with bounded gallery behavior, copy and zoom. Unsupported sources remain readable, and streaming or replaced sources cannot publish images.

- [x] 1.3 Update the shared viewer backdrop and dismissal.
  - Acceptance: Empty space closes the viewer. The picture and zoom controls do not. Escape remains available.

- [x] 1.4 Add the three local close commands and completion.
  - Acceptance: Each command follows the shortcut and never sends a prompt or interrupts work.

- [x] 2.1 Synchronize contracts and verify the combined change.
  - Dependencies: 1.1, 1.2, 1.3, 1.4
  - Acceptance: Current contracts describe delivered behavior and the relevant checks are recorded.

## Verification

- `cargo test --locked -p e-server --lib -- desktop_guidance filtered_history_resumes_per_peer` passed both controller and replay checks.
- `cargo test --locked -p e-agent --no-default-features --test antigravity_native` passed with a local ACP fixture. The desktop parent received image and chart instructions. An ordinary parent and the managed child received neither. `cargo test --locked -p e-agent --no-default-features --test pi_shared -- convergence` passed for the terminal controller and desktop observer.
- `cargo test --locked -p e-desktop --bin e-desktop -- reply_images_ image_viewer_only gallery_ content::links::images:: --test-threads=12` passed all 17 checks. Five further parallel runs of the 11 gallery and viewer tests passed after isolating decoder permits by application. The GPUI fixtures exercise scrollback, original-resolution copy, table cells, fallback links, backdrop opacity, zoom, scrolling, click dismissal and Escape.
- `cargo test --locked -p e-desktop --quiet` passed 104 tests, including keyboard completion, blocked and busy conversations, idle hide and a single temporary deletion request. The manual Release benchmark was ignored as configured.
- `cargo build --locked -p e-agent -p e-desktop --bin e-server --bin e-desktop` and `cargo fmt --all --check` passed. `cargo clippy --locked --workspace --all-targets --message-format short` passed with existing warnings.
- Synchronized the current architecture, presentation, interaction and runtime contracts. `git diff --check` and `doco check desktop-reply-images-and-quit` passed.
