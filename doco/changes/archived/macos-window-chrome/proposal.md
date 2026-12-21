<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-21T08:38:48Z archived-at=2026-12-21T08:38:53Z -->
# macos-window-chrome

## Purpose
The native title strip duplicates Desktop's workspace menu row and takes space away from the conversation. Integrate the native window controls into that row while retaining the opaque theme backgrounds.

## Scope and acceptance
- In macOS Desktop, place native close, minimize and zoom controls before Settings in a single row. Leave room for the controls in windowed mode, avoid redundant fullscreen padding, and keep menu controls distinct from the draggable and double-clickable empty area.
- The red button dismisses the single workspace without quitting. Reopening from the Dock restores that workspace, including its in-memory state. Command+W remains tab close and Command+Q remains quit.
- Keep the themed workspace and project sidebar opaque without a blur layer. Preserve other platforms, the vendor submodule and the settings format.
- Verify with a real isolated macOS window, native control geometry, close/reopen and quit, and check the compositor and theme layers. Do not change system preferences. Document the behavior and any limits of the visual checks.

## Result
Implemented the single macOS menu row and retained workspace on close. On macOS 14.7.4, AX measured all three controls and Settings centered at y=18. Window-local mouse events opened Settings and File and double-click zoomed the window. LaunchServices reopened an isolated mock bundle with the same PID, window and draft. Command+N, Command+W and Command+Q worked after reopening.

Fullscreen removed the control inset. In the revised mock build, AppKit reported an opaque window with no blur view and a unified title bar. Offscreen Metal samples of the top row, sidebar and conversation all had alpha 255 in Ferra, Dark and Light.

Acceptance remains open for physical drag and yellow-button minimize/restore. The previous build and a standalone AppKit control also failed to report a minimized window here. LaunchServices was used instead of a physical Dock click. The final desktop composite was not captured. The owner accepted these unverified items for archival.

## Verification
macOS accessibility measurements, window-local interactions, LaunchServices reopening and offscreen Metal samples were checked as described above.
