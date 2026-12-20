# Execution tasks

- [x] 1.1 Publish eligible shared Read/View result images.
  - Acceptance: External paths are never opened. A successful correlated public result survives reopen; failed, protected or missing results do not.
- [x] 1.2 Reuse desktop Markdown and remote tiles.
  - Acceptance: Both Markdown forms use only matching authorized occurrences, including history. Preserve local previews and reject stale channels.
- [x] 2.1 Validate and synchronize contracts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Scoped host and desktop tests, formatting, Clippy and Doco checks; record limitations.
- [x] 2.2 S acceptance.
  - Dependencies: 2.1
  - Acceptance: Confirm live and reopened galleries, zoom, copy, exclusion and local parity in an admitted desktop workflow.

## Verification
- Windows, shared QA target: `cargo test --offline --locked -p e-server --features lan --lib -- first_image_request remote_resources:: shared_session::content::` passed 5 tests. The same test binary passed all 8 tests selected by `shared_session::remote::projection:: shared_session::remote::link::tests::`. Covered paged history, a different file at the external path, withheld and unshared captures, mount retirement, image sizing and immutable replay.
- `cargo test --offline --locked -p e-desktop --bin e-desktop -- remote_reply_images remote_workspace_ remote_preview_ remote_history_stays_on_host gallery_ reply_images_ image_viewer_ content::links::images::` passed 26 tests; one native Claude test ignored by default. The new GPUI test failed at the missing thumbnail request with the old cwd gate and passed with remote loading enabled. It exercised a live relative image, a history link, an unrelated visitor-local file, source preservation, original image copy, viewer clicks and retirement. Loopback history, tool inspection and local image regressions passed.
- `cargo fmt --all --check`, `git diff --cached --check`, `doco check remote-image-preview` and cargo clippy --offline --locked -p e-desktop -p e-server --features e-server/lan --all-targets passed. Clippy reported warnings outside the changed code. Architecture, presentation and storage contracts updated. No native agent, two-device or macOS acceptance was run.

## S acceptance

The independent Windows harness reproduced missing Markdown and Temp tiles on `ebd6189`. Replayed on `39afa6a` and integrated `5fcc1f8` (starting the new visitor service in the fixture), both GPUI gates and the hidden native local check passed. Real loopback pairing with a deterministic Pi peer passed 15 live and cold cases, including original pixels on the private clipboard, zoom/Escape, deleted originals, visitor decoys and cross-conversation denial. Scoped tests covered grouping, source preservation and retirement. Not a physical LAN or native remote window run.

### Manual reproduction

1. Run matching live Debug builds of Desktop and its sibling service with isolated state roots. Share an ordinary disposable project and mount it on the visitor. Put two distinct PNGs in the project's images directory and a third at a public absolute path outside the project, such as `observer-2200.png` in Temp. Use an agent such as Pi that returns an image content block for a successful read.
2. With sharing on, have the agent issue consecutive Read/View calls for the images, then return a Markdown image for the first relative path, an ordinary Markdown link for the second relative path and a Markdown image for the absolute path in a completed answer. Also include a nonexistent link, a code example and a link matching only a visitor-local image. Verify the grouped tool gallery, selectable tool Preview, inline image, retained link with preview below, and text-only fallback for unavailable images. Verify the original Markdown copies unchanged. Click each available tile, zoom, copy and compare the clipboard dimensions with the published image. Escape closes the viewer.
3. Replace or delete the host files, restart, re-admit and reopen the saved conversation. Load older pages if necessary. Verify the original published images, not replacement files. Revoke the mount with a viewer open and confirm it closes. Reads made while excluded and external reads with no authorized pixels must remain unavailable. Compare local Markdown and local tool galleries separately; local history must still use its normal on-demand files.
