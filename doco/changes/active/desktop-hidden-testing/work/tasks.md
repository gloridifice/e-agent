# Execution tasks

- [x] 1.1 Add fixture-only Windows hidden startup and offscreen rendering
  - Design: [implementation](implement.md)
  - Acceptance: Reject live use, preserve normal startup, and capture a nonempty PNG with measured dimensions while the window stays hidden.

- [x] 1.2 Drive the hidden window through the launcher streams
  - Dependencies: 1.1
  - Acceptance: Exercise click, hover, drag, scroll, Unicode text and key handling in order. Reject invalid requests, keep input local and exit on quit or EOF.

- [x] 2.1 Verify Windows behavior and deliver the English acceptance skill
  - Dependencies: 1.2
  - Acceptance: Verify mock and custom fixture launches, inspect real images, check isolation and run relevant validation. Synchronize the documented workflow and validate the project skill.

## Verification
The Windows debug binary rejected missing and conflicting fixture sources before creating the requested state directory. Both the bundled mock and a custom 28-turn fixture produced real PNGs at 125% scale. Inspected scrolling, hover, title bar key handling, a 60-pixel splitter drag, Unicode entry, local copy and paste, submission and search. Invalid and oversized input recovered on the same stream. Quit and EOF returned success. The temporary layout was removed and an explicit state directory retained the demo layout.

In the final debug fixture and release mock runs, 2,505 Win32 samples detected no visible, foreground, active, focused or mouse-capturing window in either test process. Pointer position and clipboard sequence stayed unchanged. Two simultaneous hidden processes each pasted their own search text. Both builds returned a nonzero status on a broken reply pipe.

- `cargo test --locked -p e-desktop --test hidden -- --include-ignored` passed all three Windows integration tests in debug and with `--release`. They cover source rejection, PNG readback after input, drag dispatch, invalid click modifiers, recovery and shutdown. A custom fixture with a Unicode filename retained its own session ID in the requested layout. Closing the reply pipe before capture returned an error without leaving a PNG.
- `cargo build --locked -p e-desktop --bin e-desktop --release` and `cargo fmt --all -- --check` passed. `cargo clippy --locked --workspace --all-targets` finished with existing warnings outside the changed code.
- The skill validator and Node syntax check passed. Used the launcher in a persistent Node REPL with both sources and inspected the PNGs before and after interactions.
