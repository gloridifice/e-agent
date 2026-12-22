# Tasks

- [x] 1.1 Project queued, admitted and abandoned returns on the session stream.
  Acceptance: Pause, reconnect, native evidence, batches and terminal failures preserve scheduling and consumption. A discarded result is durably excluded from delivery; a reserved result rejects discard.
- [x] 2.1 Move matching Desktop strip rows into the transcript.
  Dependencies: 1.1
  Acceptance: A hidden desktop shows the queued state and frozen timer. Single-click discard removes only that row. Verify a translated intermediate frame and the final summary without duplication; check scrollback and reduced motion.
- [x] 3.1 Check native and fixture behavior and synchronize current contracts.
  Dependencies: 1.1, 2.1
  Acceptance: Record scoped checks, visual evidence and any remaining limits; keep this change active.

## Verification

- `e-agent` integration scenario `pi_shared -- interrupt`: replacement snapshot restores paused rows, wrong receipt does not admit a batch, one match admits it before settlement, queued discard excludes only that result, and discard cannot withdraw a reserved delivery.
- Hidden Windows (1500 × 1000): clicked discard, compared frozen timers, and inspected intermediate, settled and reduced-motion frames. The project tree kept only the running child after the batched move. Scrollback was exercised after settlement; arrival while already scrolled back was not separately replayed.
- Desktop runner with the actual Pi CLI and isolated loopback inference: delegated child returned before the parent reply, paused command stayed in the strip until resume, and a separate pointer-driven discard removed a command callback without sending it or losing its log. No hosted run was performed.
- Release-compatible Desktop/service acceptance build, workspace formatting, Clippy (with existing warnings), and Doco mechanical validation.
