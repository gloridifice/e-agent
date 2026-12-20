# Execution tasks

- [x] 1.1 Introduce service-owned storage and lazy identity reuse per [design](implement.md).
  - Acceptance: Concurrent inbound and outbound use shares one verified identity, existing stores reopen, errors do not replace identities.
- [ ] 1.2 Implement explicit macOS private-file selection and verified import.
  - Dependencies: 1.1
  - Acceptance: Opt-in protects the original, retains fingerprint and avoids Keychain on reopen. Invalid state fails closed.
- [x] 2.1 Route LAN connections through the local service and adapt clients.
  - Dependencies: 1.1
  - Acceptance: Same-user IPC handles outgoing pairing, retry, return and remote operations without exporting the key. Existing authorization, cancellation and remote workspace behavior still hold.
- [ ] 3.1 Synchronize current documents and verify the integrated implementation.
  - Dependencies: 1.2, 2.1
  - Acceptance: Current contracts and usage match implementation, focused tests and checks pass, independent acceptance records candidate and limitations.

## Verification

Windows x64, active worktree on `fcc68e7`. Candidate code manifest SHA-256: `773b8f568444c843a3928c356a5a0b6a319b06a0a60995c8d43c3638c6b0543f` (Git Bash: `git ls-files -m -o --exclude-standard -- Cargo.lock crates | LC_ALL=C sort | xargs sha256sum | sha256sum`, before staging). No installed service, user identity, login Keychain, external agent or live user data. Use a fresh absolute `EAGENT_CONFIG_DIR` and private `TEMP`/`TMP`/`TMPDIR`, isolated home and application data, `CARGO_NET_OFFLINE=true`, `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`, `CARGO_BUILD_JOBS=6`. The process test copies the built server to a temporary directory and launches two isolated roots on loopback.

- `cargo test --offline --locked -p e-runtime --features lan --lib -- lan:: local_ipc:: session_client::` — 28 passed, including DPAPI reopen/corruption, protocol mismatch, admission, pinning and subscription fences.
- `cargo test --offline --locked -p e-server --features lan --lib -- shared_session::identity:: shared_session::outgoing:: shared_session::gateway:: shared_session::remote::link::` — 6 passed, including shared lazy loading, retry after denial, mount isolation, revocation and idle shutdown.
- `cargo test --offline --locked -p e-client --features lan --lib -- fleet:: directory::` — 4 passed. The IPC visitor recovered interrupted membership and a lost directory after credential rotation.
- `cargo test --offline --locked -p e-agent --test lan_service` — passed. Two server processes exercised cancellation, consent, identity reuse with unavailable backing storage, scoped listing, subscription and upload, owner loss, restart, wrong pin, remembered return and revocation.
- `cargo test --offline --locked -p e-desktop --bin e-desktop live::tests::lan::remote_history` — passed, including simultaneous catalog reads, exclusion/remount, history, media, takeover, upload rejection and visitor storage privacy.
- `cargo test --offline --locked -p e-server --features lan --test architecture -- server_production workspace_has` — 2 passed.
- `cargo fmt --all --check`, `git diff --check` and `cargo clippy --offline --locked --workspace --all-targets` passed. Clippy reported existing warnings outside the changed lines.
- `doco check server-device-identity` passed the mechanical checks with open tasks as expected.

Pending: 1.2 is implemented but not built or executed on this Windows machine. On Apple Silicon macOS, run `cargo test --offline --locked -p e-runtime --features lan --lib lan::keychain::tests::` with disposable test stores. Verify the offline CLI and lock exclusion in an isolated root; never migrate a user's identity. 3.1 awaits independent S acceptance with candidate identity and platform coverage. No physical two-device or signed-app acceptance claimed.
