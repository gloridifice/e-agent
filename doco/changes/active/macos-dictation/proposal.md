<!-- doco:managed template=v1 -->
# macos-dictation

## Purpose
A new Mac installation requires a downloaded model or a configured API before dictation works. Let Desktop use the user's macOS speech service as its default recognition adapter.

## Scope and acceptance
- On macOS 14 and later, offer macOS alongside the existing recognizers. A fresh configuration selects macOS; restore saved selections, including legacy settings. Leave Windows choices and defaults unchanged.
- Use the system speech language and vocabulary hints. Require device processing unless the user explicitly allows online Apple recognition. Do not require a helper, project model or API key. Selection alone must not prompt for permissions.
- Package the permission descriptions and guide users when authorization or language assets are missing. Reuse Desktop capture, two-minute limit, preview, cancellation, original-chat insertion and optional correction. Do not change service, agent or fixture behavior.
- Verify preference migration, native framework integration and package metadata. Check live dictation, cancellation, long recordings and chat switching on an authorized Mac.

## Result
Pending — not completed.
