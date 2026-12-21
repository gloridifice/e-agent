<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-21T07:24:51Z archived-at=2026-12-21T07:25:36Z -->
# Desktop attachments

## Purpose

Desktop currently pastes text inline and only appends paths. Users need to refer to specific files without expanding pasted logs or losing the relationship between instructions and screenshots.

## Scope and acceptance

Support image and long text paste, file picking and drop, per-chat attachment cards and stable atomic inline references. Support image preview only, repeated references, attachment-only messages, safe failure and history restoration. Share the terminal paste threshold, not desktop thumbnail preferences. Keep IPC text-only and avoid arbitrary file reads from transcript text. No permanent attachment store, native upload or text preview.

## Result

Delivered desktop attachment cards, inline references, image viewing, shared temporary file writes and paste threshold, and receipt-based history restoration without changing IPC. Desktop and scoped terminal tests passed; the Windows mock exercised the composer with synthetic clipboard items. Native clipboard and drop integration were not exercised end to end.
