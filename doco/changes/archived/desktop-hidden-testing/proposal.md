<!-- doco:lifecycle v=1 created-at=2026-12-17T03:35:51Z completed-at=2026-12-21T07:24:51Z archived-at=2026-12-21T07:26:07Z -->
# Hidden Windows desktop acceptance tests

## Purpose
Agents need to inspect the actual desktop UI and exercise it while a person continues using the same Windows desktop. Restoring a window to capture it can flash the UI. System input injection shares the user's pointer and focus.

## Scope and acceptance
- Support opt-in `e-desktop --hidden` with `--mock` or `--fixture FILE` in an interactive Windows session. Reject live use before opening the service. Preserve normal visible startup.
- Start hidden and keep the window hidden through screenshots and interaction. Return fresh PNGs of the GPUI client, with coordinates that work at non-unit display scale.
- Let the launching agent drive pointer movement, clicks, scrolling, drags, text and keys over inherited streams. Preserve the user's pointer, focus and clipboard. Provide a clean exit on request and end of input.
- Verify on Windows with both fixture sources. Document the workflow and provide a project-local English skill for acceptance tests.
- Third-party windows, system dialogs, native IME composition, unattended service sessions, live agent work and a general remote control service are outside scope.

## Result
Implemented the Windows fixture launcher, private JSONL controls, offscreen PNG capture and the English [acceptance skill](../../../../.agents/skills/desktop-hidden-test/SKILL.md). Debug and release runs at 125% scale demonstrated fresh screenshots and local input without observed foreground, pointer or clipboard interference. Three Windows integration tests passed, including cleanup when a screenshot reply cannot be delivered. The controller requires an interactive Windows desktop and DirectX.
