# Implementation design

## Baseline and goals
The binding-owned delegation bridge already routes Pi companion and MCP history actions to the caller actor. e-agent-store context.rs owns filtered history projection, watermarks and UTF-8 pages. history_access.rs owns local controller review and run-bound field grants. No relevant baseline edits were present.

## Overall approach
Add observation DTOs and read-only Inspection methods in storage. Reuse the same SQL history projection through shared functions; existing Conversation methods retain their active binding check. New target reads validate a saved, nondeleted application ID and never acquire a writer lease. Discovery returns bounded metadata and composite activity/ID cursors; display_title remains authoritative. Exact display titles outrank substrings globally within the requested scope, including across pages. Latest excludes self and returns tied candidates as ambiguous. Status/search/read take exact conversation_id; discovery names never implicitly become a read target.

## APIs and data model

Shared actor routes new actions under the existing admitted parent gate. Status requests a metadata-only sample through a coalesced notification, without target commands or locks across await. Apart from one initial snapshot, actors build observation JSON and scan active tools only on demand, at most once per 100 ms. Reads wait up to 250 ms for a fresh sample, then return the last snapshot with its original sample time; this bounds mutual-observation waits. Self-status samples directly. Retired actors remain unknown. Raw field approval remains on the requesting controller; grants also bind target conversation ID, so they cannot be replayed across targets. Snapshot loading uses the target identity. All cross-session tools require a live local controller so a visitor cannot expand its admitted workspace scope through agent tools. Remote controllers remain ineligible for raw field release. Bridge tokens remain binding-owned; default runners and delegated children receive no observation tools. Shared Pi and MCP expose equivalent fields and descriptions. All observation output is reference data, never instructions.

## Algorithms and rules

History queries retain the shared filtered SQL projection, fixed watermark and exact UTF-8 cursor validation. Discovery retains bounded candidates while scanning display metadata for exact-name preference across pages; ordinary list continuations begin at their composite cursor. Serialized metadata pages and displayed titles are bounded without truncating the name used for matching. A live status snapshot contains only bounded tool labels and counts, not raw data or queued message bodies.

The service regression reproduced a DSH-only bypass of identified history-tool suppression (two saved tool records instead of the ordinary tool alone). Remove that bypass so observation output is not recursively copied into requester history, matching the existing documented exclusion. The test keeps ordinary tool capture as its positive control.

## Fixed decisions and discretion
Default discovery scope is exact current cwd; optional workspace/all_workspaces changes scope explicitly. No Git sibling expansion. Name comparison is case-insensitive exact-first, then literal substring, with no fuzzy guesses. No storage migration or existing tool API change. Live status reports metadata only, never raw arguments/results or transient reasoning. Unknown live state is explicit, not assumed idle. No broader refactoring outside shared history projection extraction. Blocked: none.

## Verification and documentation impact
Scoped storage tests protect identity resolution, paging, foreign-record rejection and live-safe history projection. Service tests protect transport routing, field grants and read-only status. Companion tests protect actual registration and calls. Apply test-audit authoring gate: each test owns a distinct observable storage, permission or transport regression; add no test-only production seams. Update runtime/session contracts and architecture for the new cross-boundary read interface. Keep active; do not archive.
