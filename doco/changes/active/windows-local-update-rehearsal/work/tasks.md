# Execution tasks

- [x] 1.1 Implement shared Windows update validation and restart worker
  - Acceptance: Reject unsafe releases; replace only Desktop after explicit confirmation, with startup failure protection.
- [x] 1.2 Integrate title bar and build identity
  - Dependencies: 1.1
  - Acceptance: Discovery, transfer and confirmation remain responsive; release builds have no local switch or rehearsal key.
- [x] 2.1 Build a signed portable rehearsal and document the delivered scope
  - Dependencies: 1.1, 1.2
  - Acceptance: A fresh outside-worktree copy launches generation A offline and can install generation B; preserve an untouched demo for the user.
- [ ] 3.1 Independently accept the native workflow on a copy
  - Dependencies: 2.1
  - Acceptance: Verify native control states, cancellation, replacement and restart, rejection of tampered input, preserved sibling service and no repeated offer. Record screenshots and generation/file evidence.

## Verification

- Built both optimized Windows x64 generations with the [rehearsal generator](../../../../../tools/windows/update_rehearsal.py). On separate portable copies, hidden live-driver pointer input exercised discovery, transfer, verification, cancellation and confirmed replacement. The worker received the new window's startup acknowledgement; the reopened window showed the new tag with no update action. The installed Desktop matched the signed target and every sibling executable and DLL retained its original digest.
- Separately rejected a changed manifest and a changed archive. Removing the feed after staging caused the new process to fail startup; the worker restored the old signed executable. Holding a second hidden Desktop window blocked replacement without closing that other window. Checked the reset script and the portable launcher setup on copies. The delivered copy remains on generation A without state initialized.
- The distribution unittest suite passed (8 tests). `cargo fmt --all --check` and `cargo clippy --locked --release -p e-desktop --all-targets --features preview` passed (existing warnings outside the updater). A separate optimized Release binary reported no rehearsal anchor or capabilities and rejected `--update-dir` even when rehearsal build variables were present.
- Live signed production updates and a resident service workload were not accepted here. Windows replacement is Desktop-only; changed companions, a changed service or IPC, and cases requiring session recovery remain manual. Independent native review remains open.
