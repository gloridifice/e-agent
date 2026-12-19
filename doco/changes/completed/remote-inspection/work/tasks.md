# Execution tasks

- [x] 1.1 Project snapshot-backed inspection at the authorized resource boundary.
  - Design: [implementation](implement.md)
  - Acceptance: Live, updated and paged calls return bounded display data. Missing, sensitive, oversized, unrelated and revoked resources fail closed. Legacy Preview and image behavior remain available.
- [x] 1.2 Render and copy approved sections in native Preview.
  - Dependencies: 1.1
  - Acceptance: Normal typed formatting, selection, result refresh, protection and copy use the current media subscription only.
- [x] 2.1 Add mounted checkout status and combine the folder and globe.
  - Acceptance: Only the owning authorized checkout supplies the branch, tracked dirty flag and upstream counts. Refresh is bounded and retired results disappear. The tooltip and local alignment survive.
- [x] 3.1 Synchronize current contracts and verify delivery.
  - Dependencies: 1.1, 1.2, 2.1
  - Acceptance: Record focused loopback, UI, formatting, Clippy and Doco checks with limitations. Leave active for independent acceptance.

## Verification

Verification: Windows, isolated configuration and temporary host, visitor, repository and conversation data.

- `cargo test --locked -p e-runtime --features lan --lib tool_snapshot::tests::` passed 3 tests covering immutable snapshots, ownership, mismatched references and size limits.
- `cargo test --locked -p e-server --features lan --lib -- shared_session::content:: shared_session::actor::tool_preview:: remote_resources:: shared_session::remote::` passed 22 tests. The live projection test checks reused activity IDs, result linkage, JSON, diffs, terminal controls, private files, credentials and overflow. The QUIC loopback denied an undelivered page, then returned its failed command and result after paging. It also checked image and subscription isolation, mount authorization, tracked changes, an untracked-only checkout, upstream divergence and stale revisions.
- `cargo test --locked -p e-desktop --bin e-desktop -- remote_ live::transcript::tests:: content::code::tests::` passed 31 tests. The desktop loopback now reads captured source after the file changes, not just the path as at baseline. It checks host branch origin, mount expiry and absence of private content in visitor state. A GPUI test uses right-click and Enter to copy a selected call and its updated result, then checks a protected reply leaves no copy action.
- `cargo build --locked -p e-desktop --bin e-desktop` passed. The hidden Windows fixture (`devices: available`, one local session, 2400×1600 at 2×) showed aligned folders and titles, a lower-right globe and `main* ↓1 ↑2`. Hover showed project actions and the device/path tooltip. Clicking expanded the mock project and moving away restored the label. The same process reported hidden before and after.
- `cargo fmt --all --check`, `git diff --check`, `cargo clippy --locked --workspace --all-targets` (existing warnings) and `doco check remote-inspection` passed. Updated architecture and current runtime, presentation, interaction and storage contracts.

No physical two-device, macOS or live-provider run. The UI fixture uses synthetic status; separate loopback tests exercised the host checkout and resource streams. Independent acceptance: reran the reviewer's Windows harness on integrated source 0b0fc0b, adapting the external probe to the Result return type and asserting each applied edit line occurs once. All 10 loopback, clipboard and workspace checks passed. The hidden 2400×1600 fixture matched title origins at 135 px, Git labels and tooltip; disconnect cleared only remote status.
