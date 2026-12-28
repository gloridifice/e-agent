<!-- doco:lifecycle v=1 created-at=2026-12-27T16:49:39Z completed-at=- archived-at=- -->
# linux-desktop

## Purpose
Linux users need the same native conversation workspace and local service as Windows and macOS. Unix process and IPC support alone does not provide a working desktop: the pinned UI graph lacks X11, LAN identity is unavailable and speech correction cannot save a key.

## Scope and acceptance
Qualify x86_64 GNU/Linux for e-desktop, e and e-server. Both Wayland and X11 must run the native GPUI client, including window operations, Chinese composition, shortcuts, clipboard, file drops and dialogs, attachments, Preview and terminal jobs. Verify real local agents, Bot coordination, persistence, speech, Debug/Preview sharing and visiting, and distribution-aware updates. Keep Release local-only. Protect credentials, private files and the existing IPC, approval and recovery boundaries. Preserve Windows and macOS behavior.

Require locked builds, isolated workflow evidence on both display systems and separate service, device, speech and update acceptance before declaring support. Include a separate packaging and CI workstream: one native payload for AppImage first, DEB, RPM and the standalone CLI. Verify installation, removal and signed release assembly on both channels. Coordinate the platform handoff with the Desktop update owner. No dependency repository changes, system provisioning, publishing or migration of user data.

## Result
Pending — not completed.
