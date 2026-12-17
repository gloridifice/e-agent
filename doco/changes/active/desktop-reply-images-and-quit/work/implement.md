# Implementation design

## 1. Baseline and goals
At dbfa899, the desktop uses AttachWithCharts for parent guidance. Desktop disables the native Markdown image loader. Tool galleries in ui/images/gallery.rs use live read IDs with tail eviction, which cannot represent replayable assistant images. ui/commands.rs owns local commands, while ui/menus/keyboard.rs chooses the close action. Preserve concurrent fixture artwork changes.

## 2. Overall approach
Use the controller advertisement at launch and replacement in e-server. Keep local image resolution, decoding, interaction and cache lifetime in e-desktop. Reuse the Markdown AST, link resolver and gallery primitives. Share one close action between keyboard and local commands.

## 3. APIs and data model
Distinguish unfinished Answer text from settled messages independently of optional wall-clock time. Keep this flag private to the desktop projection. Derive Markdown presentation from the current reply and workspace. Visible rows own cancellable background work and bounded resident photos. Keep display text and resources separate from the original copy source. No new IPC, dependency, storage or history format.

## 4. Algorithms and rules
Collect explicit image and link nodes outside code. Resolve local targets in the owning cwd, use the bounded transcript reader, gallery decoder and decoder semaphore, and discard stale results on source replacement. Only successful loads contribute tiles. Keep the link and fallback text actionable through the existing link path. Remeasure changed rows. Preserve independent tool-gallery eviction. Dismiss the shared viewer on background clicks only. Route exact argument-free close aliases before native dispatch and preserve blocked drafts.

## 5. Fixed decisions and discretion
The user approved the three desktop behaviors including aliases and temporary workspace deletion. Preserve existing controller capability semantics, link gestures and viewer controls. Private helpers and test fixture details are discretionary. No open design questions.

## 6. Verification and documentation impact
Check controller and observer guidance, settled versus streaming Markdown, unsafe and failed targets, replay, gallery limits, viewer interactions and shortcut parity. Run scoped Rust tests, formatting, Clippy and Doco checks. Update the architecture and current presentation, interaction and runtime contracts. No ADR or README change.
