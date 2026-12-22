# Tasks

- [x] 1.1 Implement typed recovery projection, safe stopping, and pre-echo interruption at the shared actor boundary.
  Acceptance: The controller can leave or recover eligible conversations without resending old input or bypassing cleanup guards.
- [x] 1.2 Distinguish approval, recovery and cleanup state in Desktop and expose a confirmed force-end action.
  Dependencies: 1.1
  Acceptance: Both close paths preserve the session; changing the model or sending a new message is possible after verified retirement.
- [x] 1.3 Verify scoped service and Desktop regressions and update the delivered contracts.
  Dependencies: 1.1, 1.2
  Acceptance: Record offline evidence and explicitly identify any checks deferred to integration.

## Verification

- `cargo test --locked -p e-server --lib actor::recovery`: three passed. `actor::bindings::tests`: two passed.
- `cargo test --locked -p e-desktop --bin e-desktop session_recovery_`: two passed. The same GPUI test binary also passed the close-shortcut and quit-alias cases.
- `cargo fmt --all --check`, `cargo clippy --locked -p e-server -p e-desktop --tests` (existing warnings), `git diff --check` and `doco check session-recovery-exit` passed.
- Native window and backend integration acceptance remain with the integration owner. The coordinator does not expose a process-cleanup receipt for outstanding managed child jobs; the service therefore holds execution if it cannot verify their cleanup.
