# Implementation

## Baseline and goals
The master checkout has no graphical binary. `e-runtime::local_ipc::Endpoint` and `shared_session` provide the same-user transport; `e-server` owns service, saved history, controller leases and lazy activation. Leave `e-agent` default and the `e-tui` rendering graph unchanged. Add the [private desktop binary](../../../../../crates/e-desktop/Cargo.toml); use [yummy-gpui](../../../../../vendor/yummy-gpui/Cargo.toml) and its kit re-export for native menus, themed controls, input and window composition. Use desktop-specific layout logic for arbitrary moving groups and edge folding. No protocol changes or implicit mock recovery.

## Overall approach
Use a native GPUI shell with app-level commands independent of transport. Delegate IPC and fixture generation to workers, not to the render loop.

## APIs and data model
The GPUI root owns workspace layout, UI-only tab keys, focus, isolated draft inputs, scroll and preview state. A recursive split tree has exactly one project tab, unique conversation keys, bounded ratios and no empty leaves.

## Algorithms and rules
Drag computes a target before mutating; cancel is a no-op. Persist validated layout and preferences separately from server-owned facts and mock data. Animate changes, but never interpolate pointer tracking or delay actions. Attach through bounded background transport outside GPUI rendering. Match updates to stable per-attachment keys, preserve controller generation and binding, detach on close and display service errors without faking success. The fixture driver implements the same app-level command/event boundary and never connects to the service. Saved sessions use existing storage discovery and reattach through IPC, not through native adapters. Keep service history authoritative and credentials outside the UI.

## Project management and composer expansion
Keep option column layout in yummy-gpui, not project policy. The desktop defines actions, destructive confirmation and popup placement. Hiding a project is reversible local UI state. Deletion is offline application-history maintenance owned by e-server storage: select by exact workspace rather than the Git repository, verify leases before mutation and never delete a checkout or provider data. No service protocol extension is planned.

Use the terminal as the interaction reference, not a dependency. Combine local desktop operations with capability catalogs received for the current attachment. Presentation tokens must round-trip to ordinary command and path text. Keep filesystem work off the render thread and preserve the service’s admission and recovery rules. Use the existing tool facts and retained snapshots for Preview, without adding full tool payloads to the sidebar or layout file.

## Fixed decisions and discretion
Service ownership, native rendering and isolation of mock state are fixed. Component composition, icons, easing and spacing may be tuned after visual inspection.

## Verification and documentation impact
Exercise native Windows launch and fixture interactions, IPC against an isolated server, layout invariants and error paths. Run workspace formatting, lint and scoped tests. Update current architecture and development workflow for the additional frontend and submodule. No edits to README or the HTML study in this checkout.
