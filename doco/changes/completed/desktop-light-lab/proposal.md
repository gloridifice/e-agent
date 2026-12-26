<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-26T10:20:50Z completed-at=2026-12-26T10:57:33Z archived-at=- -->
# Compare desktop daylight palettes before selecting one

## Purpose
The built-in Light preset uses pure white across most of the desktop. Compare softer reading surfaces against that baseline in the same conversation before deciding whether to change the application.

## Scope and acceptance
Provide a standalone HTML design sample in the preview worktree. Keep it usable offline without a server, with Chinese controls, named candidates, palette references and a clear way to report a choice. Preserve the visible example across palette changes. Compare the current Light preset with alternatives in short conversations, tool activity and code. Let the reviewer adjust the light surfaces and compare two palettes in place. Verify visual and keyboard interactions in a browser. Keep the sample separate from the website, native clients, user settings and build. No product contract changes or final palette selection are in scope.

## Result
Delivered the offline [palette comparison](../../../../demos/desktop-light.html), including the Light baseline and eight candidates. The manual exploration ended without changing the clients or choosing a shipping palette.

Verification: In offline Chromium, verified keyboard switching, the comparison divider, brightness and code contrast controls, retained drafts and tool selection, and the copy payload. Inspected the conversation, code and tool views at desktop and narrow widths.
