<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-21T07:24:53Z archived-at=2026-12-21T07:27:18Z -->
# Native desktop workspace

## Purpose
The terminal and the disposable HTML study do not provide a native graphical workspace for parallel agent conversations.

## Scope and acceptance
Build a Windows-first GPUI desktop executable on yummy-gpui, pinned as a submodule. Use the existing service and saved conversations directly; retain an explicit, isolated fixture mode for debugging. Keep the Chinese Ferra workbench, scrollable composer, independent previews, adjustable dock groups and restrained motion. Move Settings to the leading title-bar position without the three navigation buttons.

### Non-goals
No WebView, separate agent runtime, new authentication or wire format, OS floating panes, or changes to the default TUI executable. Cross-platform delivery outside Windows is not required yet.

### Acceptance
- A developer can build the sibling server and native client from a checkout with the submodule. The normal client can create, reopen, send, receive streaming output, observe control changes and interrupt through shared IPC. Errors stay visible; mock data is opt-in.
- Users can search across projects, add a workspace, use multiple independent sessions, drag one tab or a whole group, split, merge, fold, resize, maximize and restore layout on restart. Closing a tab does not cancel accepted work.
- Native controls, keyboard input, preview interactions, status hierarchy, animation and reduced motion are verified on Windows against the polished prototype. The composer scrolls with the conversation.
- Document build, mock, state ownership and service boundaries. Check formatting, lint, focused tests and end-to-end startup.

## Result
Implemented a private, Windows-first `e-desktop` binary sharing the existing service and history. The native Ferra workspace has persistent split and tab layout, per-conversation previews, a scrolling composer and optional reduced motion. Explicit mock and JSON fixture modes use a separate driver and layout file. No wire changes or changes to the default CLI package were needed.

Windows checks covered real service and Pi CLI traffic against a local test provider, including interruption and recovery. The focused desktop, storage and architecture suites passed, as did workspace formatting, Clippy and local CLI package verification. Non-binary agent questions require terminal takeover. Other desktop platforms and live provider accounts were not verified.
