# Implementation design

## 1. Baseline and goals
The [desktop entry point](../../../../../crates/e-desktop/src/main.rs) selects a live or fixture driver and opens one GPUI Kit window. The [interaction benchmark](../../../../../crates/e-desktop/src/interaction_perf.rs) already dispatches GPUI events in tests. Cutty temporarily shows hidden windows to capture them. With GPUI 0.3.14 on Windows, DirectX readback produced the full hidden client. [PrintWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-printwindow) returned success but produced effectively blank frames.

## 2. Overall approach
Keep the feature desktop-local. Enable the pinned Windows GPUI backend's test-support feature for offscreen readback. Retain normal GPUI startup, fonts, assets, fixture driver and views. A Windows-only controller owns hidden window setup, frame progress and JSONL dispatch. Isolate external UI effects and clipboard access in hidden mode. The session service and its protocol stay unchanged.

## 3. APIs and data model
Select `--hidden` only for Windows fixtures. Use a temporary layout unless an explicit state directory is supplied. Announce readiness with the PID, physical client dimensions and scale. Exchange one UTF-8 JSON object per line on inherited stdin/stdout. Serialize actions and replies with bounded buffering and report errors without dispatching invalid commands. Return a unique temporary PNG path after encoding completes. Quit on EOF, broken transport or explicit quit. No shared control endpoint.

## 4. Algorithms and rules
Create an [invisible window](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#window-visibility) with focus disabled. Use [SetWindowPos](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos) with SWP_NOACTIVATE and SWP_NOZORDER to size the client. Report actual dimensions in case of OS limits. Use application thread updates to run pending frame callbacks and draw before hit testing or reading pixels. Keep blocking I/O and PNG encoding off that thread. Convert screenshot coordinates into GPUI positions. Dispatch GPUI events directly, including paired button and key releases. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) writes to the shared input stream, and GPUI’s native mouse-down handler requests [mouse capture](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcapture). Bypass both by targeting the in-process window. Keep the clipboard local to that process.

## 5. Fixed decisions and discretion
The user selected Windows fixture acceptance only. Use the inherited process boundary for the controller lifetime. Commands cover screenshots, status, clicks, moves, drags, wheel deltas, key chords, Unicode text, bounded waits and quit. Exact helper names and test organization remain local choices.

## 6. Verification and documentation impact
Exercise the compiled program with both fixture sources. Inspect PNGs before and after interaction and check visibility, foreground ownership, mouse capture, text, errors and clean shutdown. Run focused Rust checks and validate the English skill. Update the desktop architecture, relevant interaction contract and development workflow. No service contract or ADR changes.
