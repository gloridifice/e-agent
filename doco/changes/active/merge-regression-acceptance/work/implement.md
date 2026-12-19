# Post-merge acceptance design

## 1. Baseline and goals

Test dev/main at `0b10615` or a named descendant. The worktree was clean before adding this QA package. Record later product edits, hashes of executables actually driven and the test OS. `git show --remerge-diff 60e1865` locates the 13 conflicts between `6a1f2dd` and `5755155`; `git show --remerge-diff 0b10615` locates the four between `60e1865` and `f27141e`. Inspect the parents as well: a remerge diff includes adjacent integration work, not just conflicts. Older builds are not evidence for this revision.

## 2. Overall approach

Start with the [Desktop UI](../../../../../crates/e-desktop/src/ui.rs), then follow the observable effect through the client and service. Check the following paths even when Git combined them without a textual conflict.

| Boundary | What overlapped | Risk and task |
| --- | --- | --- |
| Desktop state and controls | Demo, desktop and live drivers, conversation toolbar, menus and Settings | Fleet events displace setup or permissions; local controls leak into visitor tabs. 1.2, 2.1 |
| IPC and actor | Runtime protocol and shared messages, service admission and actor dispatch | Host management competes with permission levels. Disconnect, retirement and queue removal can act on the wrong generation. 1.1, 2.1–2.2 |
| Transcript and test launcher | [Transcript](../../../../../crates/e-desktop/src/live/transcript.rs) and [Claude harness](../../../../../crates/e-agent/tests/claude_native.rs) | Lost media origin, wrong history sequence or missing read-only coverage. 1.3, 2.2 |
| Desktop input | Root key capture, [shortcuts](../../../../../crates/e-desktop/src/ui/menus/keyboard.rs), native menus, hints and terminal input | Composition, device dialog and workspace compete for the same key. 1.2, 3.1 |
| Clipboard and media | [Imports](../../../../../crates/e-desktop/src/ui/imports.rs), clipboard decoder and [remote viewer](../../../../../crates/e-desktop/src/ui/images/remote.rs) | Lost TIFF handling, visitor scratch files or missing full-size images. 1.3, 3.1 |
| Platform startup and docs | Both merges touched [architecture](../../../../architecture.md); inspect live startup, platform lookup, storage aliases, manifests and lockfile | Broken local discovery, temporary paths, shell cleanup or Windows-only identity setup on another OS. 1.1, 3.2 |

## 3. APIs and data model

No new interfaces. Trace Desktop commands and events to local IPC 46 or the separately admitted visitor stream. The host owns submission IDs, projected text boundaries and media publications. Match the current mount, subscription and transcript source; a display path is not a file capability. Follow [device behavior](../../../../specs/interaction-and-sessions.md#remote-workspaces-windows), [LAN admission](../../../../specs/runtime-and-adapters.md#lan-admission-and-control), [IPC](../../../../specs/runtime-and-adapters.md#shared-session-ipc) and [persistent boundaries](../../../../specs/configuration-and-storage.md#execution-host-bookmarks).

## 4. Algorithms and rules

Exercise a baseline action, change one owner or lifetime, then repeat with current and stale state. Check the effect in both host and visitor, not just the return code. During input composition, native text takes precedence, then the open device dialog, then workspace shortcuts. Check [presentation](../../../../specs/presentation.md#native-desktop-workspace) before and after resizing. TIFF is a macOS clipboard exception, not an expanded remote decoder. Do not change algorithms or acceptance thresholds.

## 5. Fixed decisions and discretion

Use isolated disposable state, synthetic markers, private fixture clipboard and loopback only. No user credentials or personal sessions, hosted prompts, real network sharing or OS settings changes. Use the [hidden driver](../../../../../.agents/skills/desktop-hidden-test/SKILL.md) on Windows and only the [isolated Messages fixture](../../../../guides/testing.md#claude-code-compatibility-gate) for native Claude tests. Choose safe test order and tooling locally. A missing platform or permission blocks that layer. Do not repair product code during independent QA.

## 6. Verification and documentation impact

Follow [testing guidance](../../../../guides/testing.md) and [task gates](tasks.md). Separate direct execution from reviewed evidence and inspection. For failures record the smallest reproduction, impact, expected and actual behavior, owning path and retest. Recheck affected cases after fixes. No changes to current architecture, specs, decisions or persistent formats are planned.
