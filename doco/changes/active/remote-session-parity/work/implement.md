# Implementation design

## 1. Baseline and goals
Clean baseline 6d2df71. Desktop content.rs short-circuits non-user remote items into SelectableText. ui/devices/connected.rs builds remote_rows separately from ui.rs project_rows. desktop.rs matches, row_action and snapshot exclude remote visibility. desktop/remote.rs loads paged host_catalog.rs summaries with no host visibility. The service already projects remote events and authorizes resources separately. This is a presentation and preference change, separate from doco:remote-workspaces admission and reachability.

## 2. Overall approach
Feed a single Desktop rendering path from the existing projected items. Extract the common project and session presentation from the local path; keep actions bound to typed local or remote identities. Do not turn remote paths into local project keys. Keep local behavior as the reference. Use a source-aware resource policy throughout, including nested Markdown and table extensions, links, previews, icons, thumbnails and command logs. For remote requests use only authorized host resources scoped to the current subscription; if unsupported, retain text or the normal unavailable affordance. Do not enable arbitrary path reads or pass raw tool output, private data or local handles through the projection.

## 3. APIs and data model
The host Desktop owns local visibility. Publish its hidden/settled ordinary session IDs to the service on the local management channel at initialization and on changes, via bounded updates or batches. Keep an in-memory host projection independent of workspace publication. Include a default-visible, backward-readable visibility hint in authorized conversation summaries; never send hidden IDs outside the requested catalog scope. Keep history searchable. Do not depend on reading a shutdown-only layout file for live state. No service writes to local desktop preferences.

Visitor-side effective visibility is explicit Show/Hide or inherited host state. Store only explicit overrides as a new optional, backward-compatible collection in private frontend state keyed by a stable opaque digest of the domain-separated host fingerprint, workspace ID and conversation ID. No title, transcript, paths, remote session list, tab, draft, model or credential. No entry for transient/empty IDs. Remove preferences on explicit forget. Keep demo state isolated. Preserve existing local snapshot fields and loading defaults. Use compatible serialization; handle protocol evolution explicitly if needed. No grants derived from preferences.

## 4. Algorithms and rules
Apply fresh hints on authorized catalog refresh (including re-expansion and reconnect); never override explicit choices. Hide closes the visitor tab and removes the idle row; reopening a hidden search result explicitly shows it. A normal open or closing only a tab does not pin or hide. New conversations start visible. Do not silently close active tabs or interrupt work on host changes. Respect observer/controller and busy state for Stop and shortcuts. Continue pagination past hidden rows, keep search and navigation consistent and ignore stale mounts/replies. Unavailable host state is not deletion; offline views expose no cached content. Keep file I/O off the render path and rendering bounded. Do not regress local animation, saved order, drag, context menus, tab, draft or temporary workspace handling.

## 5. Fixed decisions and discretion
Shared components, authority boundaries, tri-state inheritance and isolation are required. Names, helper interfaces and equivalent bounded transport details are discretionary. Stop and flag material scope or security conflicts rather than relaxing contracts. Do not extend pairing or grant filesystem access for fidelity.

## 6. Verification and documentation impact
Compare real local and visiting views and run focused tests for the cases in [tasks](tasks.md), including a host and another independent visitor and colliding IDs. Update current presentation, interaction, storage and runtime contracts and architecture where delivered behavior changes. Preserve existing unimplemented LAN acceptance obligations. No README updates.
