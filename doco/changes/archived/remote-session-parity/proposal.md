<!-- doco:lifecycle v=1 created-at=2026-12-19T12:55:34Z completed-at=2026-12-21T08:40:57Z archived-at=2026-12-21T08:41:02Z -->
# Share desktop session components across execution hosts

## Purpose
A visitor sees plain assistant text instead of Markdown and a separate, simplified sidebar listing historical sessions. A host and its visitors need the same desktop presentation without sharing private UI state or filesystem authority.

## Scope and acceptance
- Reuse the actual local transcript, tool, Preview, project and session components for remote data, not replicas. For the same authorized snapshot, viewport, theme and fonts, match local Markdown, code, tables, math, diagrams, charts, selection, original-source copy, streaming and restored history. Match sidebar layout, hover actions, selection, status, motion and keyboard behavior. Differences are limited to device identity, connection, available data/resources and granted actions.
- Treat visibility as independent of tabs and authorization. A visitor inherits the host's unhidden rows, including new sessions, until explicitly hiding or restoring a row. Preserve these overrides per visitor, host, workspace and session across refresh, reconnect and restart. Hidden rows remain searchable online. Opening a hidden result restores it for that visitor only. Other visitors and the host remain unaffected.
- Preserve local state and behavior, including existing saved layouts, order, hidden rows, drafts, tabs, temporary sessions, local paths, tool snapshots and active work. Do not persist remote content or catalogs. Only opaque visibility preferences may be added. Never resolve visitor-side host paths or run unauthorized operations. No new file access, authentication changes, device dialog redesign or changes to local session semantics.
- Independently verify Windows and macOS, both host directions, with isolated data, realistic UI interactions and local regression checks. Distinguish actual two-device results from fixtures. Report missing platform evidence as outstanding.

## Result
Delivered shared desktop transcript and sidebar presentation for remote sessions, with visitor visibility preferences and host-scoped resources. Windows scoped regressions, loopback and independent hidden UI checks passed. Physical Windows/macOS two-device comparisons in both directions were not run; the owner accepted this limitation for archival.

## Verification
The recorded Windows run passed 76 desktop cases and scoped server, client and IPC tests. Independent Windows checks included local rendering comparisons and remote loopback; neither constitutes physical LAN acceptance.
