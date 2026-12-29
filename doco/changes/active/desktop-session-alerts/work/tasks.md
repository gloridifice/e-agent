# Execution tasks

- [x] 1.1 Derive two independent actor slots from [settlement and visible decisions](implement.md#server-projection).
  - Acceptance: Final results survive the next start without requiring a work watcher. Approval A to B advances even while Blocked. Withdrawal clears the slot. No false result for housekeeping, auto-approval, cancellation, uncertainty, child completion or intermediate queue success.
- [x] 1.2 Extend the existing [activity frames](implement.md#3-apis-and-data-model) through local IPC and authorized LAN, coordinating compatible endpoint versions.
  - Dependencies: 1.1
  - Acceptance: Slot-only changes reach closed tabs without another reader or clock reset. Hidden decisions leak neither data nor revision changes. Verify maximum frame bounds, incompatible endpoint rejection, direct-client decoding, proxy checks and mount revocation.
- [x] 1.3 Derive [client reminders](implement.md#client-projection) before UI view coalescing.
  - Dependencies: 1.2
  - Acceptance: Fresh snapshots and reconnects stay silent. Unchanged sibling grants retain continuity. Exercise same-kind replacements, coalesced results, simultaneous slots, actor replacement, stale readers, activation and fast retirement. Removal never implies success; sidebar unread state is unchanged.
- [x] 2.1 Implement [Desktop policy](implement.md#desktop-policy-and-adapters), segmented General settings and persistence.
  - Dependencies: 1.3
  - Acceptance: Only selected details appear. Shared choices survive switching and restart. Verify the focus matrix, no replay after suppression and at most one channel per reminder.
- [ ] 2.2 Integrate native Windows and macOS delivery and navigation.
  - Dependencies: 2.1
  - Acceptance: Native alerts respect permissions, replace stale entries where supported and reopen the correct accessible conversation without claiming control. Verify denied permission, observer navigation, a retired actor and revoked access.
- [ ] 2.3 Integrate asynchronous sound-only delivery and preview.
  - Dependencies: 2.1
  - Acceptance: Audible cues honor volume without a banner or notification permission. Off stays silent. Verify Linux exposes only Sound only and Off, with no native notification integration.
- [ ] 3.1 Verify packaged workflows and synchronize delivered contracts.
  - Dependencies: 2.2, 2.3
  - Acceptance: Exercise two conversations, a second app, closed tabs, queued work, native clicks, sound preview and Off on packaged Windows and macOS. Record scoped checks, startup/retirement observations and explicit gaps per [verification](implement.md#6-verification-and-documentation-impact). Update affected current documents and validate Doco.

## Verification

- Windows: `cargo check -p e-server --features lan`, `cargo check -p e-desktop` and the combined LAN build passed during implementation. `cargo clippy --all-targets --locked` passed for the default workspace members with existing warnings.
- `cargo test --offline -p e-client -p e-server --lib activity` with LAN and the local catalog enabled: four passed. Coverage includes viewer-specific slots, repeated question replacement, mount inheritance, reconnect baselines and coalesced completion. Rerun with the LAN negotiation test after clock and access changes: all five passed. `cargo test --locked -p e-server --test architecture` passed all 13 checks. `cargo check --locked -p e-client --no-default-features --features direct` passed.
- `cargo test --locked -p e-agent --test pi_shared -- queue` passed. The Pi service fixture covered detached work, uncertain delivery, takeover and queue recovery. The activity reader saw no intermediate outcome and exactly revision 1 on final success.
- Compact JSON sizing exercise with maximum counters, opaque IDs and both slots: 11,866 bytes for 32 live samples and 16,621 bytes including 32 removals, below the 32 KiB LAN limit. This is a shape estimate, not a wire round trip.
- Windows: `cargo test --locked -p e-desktop --bin e-desktop -- session_alerts_respect_focus legacy_appearance_defaults` passed both tests after resolving a GPUI test macro import collision. `cargo build --locked -p e-desktop --bin e-desktop` passed. Hidden mock (1500 × 1000, 125%): clicked General → Notifications, disabled completion, switched System → Sound only → Off → System, and confirmed details and switch retention. Selected Soft and raised volume from 70% to 75%; both survived switching Off and back. No OS action or sound triggered in hidden mode.
- `cargo tree --locked --target x86_64-unknown-linux-gnu -p e-desktop --depth 1 -e normal` lists CPAL and no native notification binding. The corresponding Apple Silicon graph lists CPAL and objc2-user-notifications. `cargo fmt --all --check` and `git diff --check` passed.
- `cargo test --locked -p e-desktop --bin e-desktop unopened_session_activity -- --ignored` passed with a disposable manual-permission config and Python fixture. The local and mounted clients observed pending approval and withdrawal without an open tab, followed by observer attach, tab close, remount and interruption. External notifications were disabled in both test views.
- `cargo clippy --workspace --all-targets --locked` passed with warnings outside the new reminder code.
- Final activity and LAN rerun: all five tests passed including actor replacement, simultaneous decision and result priority, withdrawal without result replay, and removal before the next observation. Formatting and diff checks passed.
- Windows first-use regression: a native adapter probe with a fresh per-run AppUserModelID, silent audio and suppressed banners reproduced `0x80070490` before the fix. After the fix, the test and subsequent session notification each appeared once in Windows history, reported permission enabled and were removed. A registry-only denial simulation still returned Enabled from WinRT, so denial remains unverified.
- Windows notification icon: Preview `cargo check` passed. A registration probe confirmed that the standalone icon matches the embedded ICO and repeat registration leaves it unchanged. A silent native banner showed the E icon with a fresh AppUserModelID. The existing ID still showed the old placeholder in the same Windows session despite the updated registration; recheck after sign-in. Notification Center and Settings visuals remain unverified.
- Platform acceptance remains open: test packaged Windows and macOS delivery, permission denial and click activation, and real sound output on all three platforms. The Linux and macOS dependency graphs are not native builds. Startup and fast temporary-session retirement timing have not been measured on packaged applications.
