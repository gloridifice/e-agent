# Execution tasks

- [x] 1.1 Implement the stable update control and restart menu
  - Design: [implementation](implement.md)
  - Acceptance: Correct location, theme colors, fraction and ready shape, version information, and dismissal in native Desktop.
- [x] 1.2 Implement both restart paths and checkpoint safety
  - Acceptance: Real restart restores the tabs, selection and layout or leaves them closed for that launch; drafts, data and security guards are preserved.
- [x] 2.1 Synchronize the current contracts and build a fresh rehearsal
  - Dependencies: 1.1, 1.2
  - Acceptance: Updated documentation and pristine portable signed bundle.
- [x] 2.2 Independently accept the update menu and both restart paths
  - Dependencies: 2.1
  - Acceptance: Reproduce the native flows on untouched rehearsal copies; inspect style, private drafts, layout and replacement evidence.

## Verification
- `cargo fmt --all --check`, `git diff --check`, and scoped release Clippy with `update-rehearsal` passed. Clippy reported existing warnings in `e-runtime` and `e-agent-store`.
- The [rehearsal generator](../../../../../tools/windows/update_rehearsal.py) built both locally signed Windows x64 generations. The handoff bundle remains untouched at generation A; all native tests use separate portable copies.
- Hidden native Desktop at 1500 × 1000, Ferra/Chinese and Light/English: verified stable arrow placement and cutout, clockwise partial progress and full ring, green ready state, and dismissal/reopen without losing the verified package.
- Real Desktop successor tests passed for restore, skip, empty workspace, and an untouched provisional tab. Restore recovered both open tabs, the selected tab and split layout. Skip opened no tabs and retained the normal disk layout during startup; explicitly reopening recovered the draft and history. An unrestorable draft blocked restart and showed why. A separate read-only subscriber kept each test service in use; its PID and companion file hashes were unchanged and the store recorded no deliveries.
- Independent hidden Windows acceptance on copies of 08109dae verified the progress sequence, dismissal and reopen, both restart choices and the blank menu. Successors matched the target digest, the service PID persisted, and history and drafts survived with zero deliveries. Evidence: e-update-menu-independent-08109dae/{restore,skip,blank}. Published feeds and live provider work were not exercised.
