# Tasks

- [x] 1.1 Add isolated adapter generation and compaction evidence.
  Acceptance: private bounded calls, no tool use, no native history or ordinary run interference.
- [x] 1.2 Coordinate title and cleanup jobs in the service.
  Acceptance: first send and successful compactions only, durable override, fenced updates and private replies.
- [x] 1.3 Project and edit titles in both clients.
  Acceptance: saved title visible in history and live clients, manual and automatic modes, animated replacement.
- [x] 2.1 Implement local and cloud speech capture and model management.
  Acceptance: selectable verified downloads and cancellation, explicit endpoint, no recorded files.
- [x] 2.2 Integrate Desktop settings, activation and draft insertion.
  Acceptance: first-use guidance, all three triggers, optional cleanup, cancellation, no automatic submission.
- [x] 2.3 Separate CPU helpers from Desktop and manage the installed resources.
  Acceptance: both Windows helpers build outside the client and ship with it; Desktop verifies each executable against its build-time digest; settings and title bar share model download progress. Tests cover stalled I/O, byte-range resume, restart, cleanup failure and retry.
- [x] 2.4 Keep dictation independent of focus and draft edits. Finish into the original composer on chat switch, tab close, capture interruption or timeout. Recover available text on recognition failure and orderly exit, without submitting or stealing focus.
  Acceptance: verify editing, overlay Escape, cancellation and overlapping chat completion with the desktop fixture; check recovery and document hardware limitations.
  Verification: `cargo test --locked -p e-desktop --bin e-desktop -- dictation correction::tests drafts::tests` passed (live provider ignored). The hidden 1200×800 correction fixture kept recording after editing, dismissing the model picker and clicking the transcript. Finish inserted at the moved caret. Switching to Beta allowed immediate recording and cancellation there while Alpha received its corrected text. Closing and reopening Alpha preserved the result. Hardware loss, native app deactivation, IME and quit during real capture remain unverified.
- [x] 3.1 Synchronize documentation and verify integration.
  Dependencies: 1.1, 1.2, 1.3, 2.1, 2.2, 2.3
  Acceptance: relevant tests, build and user-flow checks recorded with any remaining limitations.

Deferred: real microphone and IME checks, recognition quality across languages, live provider and deployed DSH checks, and installation from a signed Desktop release. Isolated generation is available only on Pi and DSH WebSocket, and retitling requires successful summary evidence.
