# Implementation design

## 1. Baseline and goals
At 8cc48fe1 the [Desktop composer](../../../../../crates/e-desktop/src/ui/conversation.rs) has space before dictation. The [panel host](../../../../../crates/e-desktop/src/desktop/panels.rs) owns interactive terminal tabs. Their [screens](../../../../../crates/e-desktop/src/ui/terminal.rs) own a PTY job and close on exit. The [service catalog](../../../../../crates/e-server/src/delegation/catalog.rs) registers shared tools for Pi and MCP. There is no project action file or task control in this path.

## 2. Overall approach
Desktop owns action parsing, watching, trust and process lifetime. Observe only visible local chat directories; do bounded reads and parsing off the UI thread. Use the existing PTY, job and terminal grid. Let a workspace retain a terminal view independently of its optional presentation in a movable panel. Give the service only a static read-only configuration reference, with no dependency on Desktop.

## 3. APIs and data model
A workspace is keyed by execution directory. Decode the ordered TOML array entry by entry, with unique names, relative cwd, string environment, shell command, kind and Lucide presentation. Track the approved execution settings in memory. Never persist output or grants. Use distinct identities for configuration revisions and runs so a stale click cannot operate a replacement. Surface launch and exit events to the owning Desktop through bounded channels; interactive terminals still close on exit.

## 4. Algorithms and rules
On content change replace the available definitions, revoke changed grants, and keep old active runs reachable even when removed. Do not run on reload. Show the exact command, directory and environment before approval, initially select Cancel and revalidate the identity at dispatch. Launch with the platform shell and configured environment. Block reentry until exit; stop only through the tracked PTY. Right-click reveals output; closing the presentation does not drop a running workspace job. Exclude visitor paths before file access. Keep existing input controls and reserve an overflow slot on narrow docks. Respect reduced motion.

## 5. Fixed decisions and discretion
Use the existing bundled GPUI Kit Lucide set, with fallback icons. Reuse Desktop menus, theme and terminal components. The new parent tool `e_workspace_config_help` accepts no arguments and returns format and examples on demand. No new privileges or storage migrations. Exact layout metrics and private helpers are discretionary.

## 6. Verification and documentation impact
Exercise decoding, replacement, approval, actual process output and exit, and parent tool lookup. Check the Windows hidden fixture with a local disposable project, including clicks, hover, reload, stop and narrow layout. Run scoped tests, formatting, Clippy and Doco checks. Synchronize current architecture and relevant specs. No ADR change.
