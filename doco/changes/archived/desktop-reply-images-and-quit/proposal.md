<!-- doco:lifecycle v=1 created-at=2026-12-17T02:31:03Z completed-at=2026-12-21T07:24:52Z archived-at=2026-12-21T07:26:53Z -->
# desktop-reply-images-and-quit

## Purpose
Desktop users currently have to find a generated image outside the reply. The image viewer hides the conversation completely, and the composer has no local equivalent of the close shortcut.

## Scope and acceptance
Guide desktop-controlled parent agents to present generated or edited local images in Markdown. Keep terminal launches, children, ordinary prompts and WebSocket DSH unchanged. In completed desktop replies, including history, show local Markdown images in place and keep ordinary Markdown image-file links with a preview below. Support workspace-relative and absolute paths, the existing gallery formats and limits, original-resolution copy and zoom. Retain readable links on failure. Never fetch remote images, infer images from bare paths or code, or persist pixels.

Use a 65% black backdrop in the shared desktop viewer. Clicking empty space dismisses it. Image and toolbar interaction and scrolling keep it open. Preserve Escape, Close and motion preferences.

Offer <code>/quit</code>, <code>/q</code> and <code>/exit</code> as local desktop completions. They obey the close shortcut's guards and terminal checks, hide idle ordinary sessions, delete idle temporary sessions and their workspaces, and close only the tab during work. Never submit these commands to an agent or queue.

## Result
Implemented and verified in the workspace. The controlling desktop opts into local image guidance at parent launch or replacement. Completed replies and history share the desktop gallery controls, the viewer supports backdrop dismissal, and all three commands use the close shortcut action. No new IPC or storage format was needed.
