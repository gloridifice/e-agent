<!-- doco:lifecycle v=1 created-at=2026-12-29T07:31:43Z completed-at=- archived-at=- -->
# desktop-session-alerts

## Purpose
People working outside Desktop miss finished runs and leave agents waiting for decisions ([#31](https://github.com/gloridifice/e-agent/issues/31)). Offer native notifications or a lightweight sound without requiring open conversation tabs. Both modes must consume the same live facts and attention policy.

## Scope and acceptance
- In Desktop initial setup and General settings, use a segmented selector for System (where supported), Sound only and Off (default). Show only the selected mode’s details. Both enabled modes share four initially enabled event switches: completion, failure, approval and question. Keep choices locally across restarts.
- While Desktop is in the background or minimized, all four kinds are eligible. In the foreground, alert only for decisions in other conversations. Never interrupt someone viewing the target. Include closed tabs for ordinary local and authorized mounted sessions. A visitor must not receive alerts for decisions hidden from that visitor.
- Windows and macOS use native notifications and OS sound/quiet settings. Show event, project and conversation labels only. Replace per conversation where supported, clear obsolete decisions and navigate on click without deciding anything. Sound only uses E-owned cues, volume and preview without OS notification permission or banners. Off delivers neither. Linux offers Sound only and Off (default), without a system notification adapter.
- Deliver the latest relevant reminder per conversation, not an event log. Rapid updates may coalesce. A replaced request of the same kind is new; an already withdrawn request must not alert. Starting more work must not repeat the previous result. No alerts from restoration, reconnect, intermediate queue successes, individual tools, child completions or user cancellation.
- Extend the existing read-only session activity snapshots with two independently revisioned facts: current decision and latest settled result. Derive reminders in e-client for both modes. Do not add a subscription, grant control, or change sidebar unread semantics. Coordinate compatible client and service upgrades and document transport, presentation, navigation and preferences on delivery.
- No post-exit delivery, tray daemon, inline approval actions, TUI or mobile notification UI, or guarantee of delivery across disconnects or actor retirement.

## Result
Pending — not completed.
