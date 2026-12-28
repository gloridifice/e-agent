# Implementation design

## 1. Baseline and goals

Clean worktree from `bd3dd981`, the yummy-gpui submodule at `1ea6eb95`. `gpui-kit 0.11.0` with defaults off brings `gpui-pre-platform 0.3.14` Wayland but not X11. `e-agent` uses arboard without Wayland data control. `e-runtime::platform` supplements GUI PATH only on Mac. The Unix IPC, PTY, CPAL, file references and shared actor already exist. Linux lacks the LAN identity backend and native correction key storage. Windows owns the installed-file updater. Do not treat Unix compilation as product acceptance.

## 2. Overall approach

Select both GPUI platform features in the Linux native UI graph, without editing the submodule. Desktop owns app identity, decorations, focus and display constraints. Use GPUI text input, clipboard, external paths and portal dialogs, not a second toolkit. The CLI independently selects arboard's Wayland data control with its X11 fallback. Keep shared search and child PATH in `e-runtime`, not per-adapter launch scripts. Keep existing Linux storage defaults; use disposable overrides for qualification.

## 3. APIs and data model

Keep local IPC and LAN versions and actor ownership unchanged. Share the existing Unix owner-only identity implementation through `Identity::load_or_create`; no new key format. Use the same server-side workspace validation entry point `host_catalog::files::ordinary`, checking Linux filesystem type on an open directory. Keep the UI suggestion separate from listen authorization. Desktop correction's private `read`, `save` and `remove` API runs on the dedicated worker; use the locked oo7 Secret Service backend, fixed application and account attributes and sanitized errors. Never persist secrets to a config fallback.

## 4. Algorithms and rules

Preserve absolute inherited PATH entries first, then system and per-user locations; ignore relative and unrepresentable roots. Do not source a profile. Preserve same-user Unix peer checks, Bot grants, interrupt and queue semantics. Keep nonlocal or unknown volumes out of sharing; do not infer trust from interface discovery. Never bypass helper digest checks for development. Use the existing helper protocol and model manager. Qualify IME commit/cancel before claiming key routing; exercise remote drafts separately from local paste files.

## 5. Fixed decisions and discretion

Target GNU/Linux x64. Native toolchain and display provisioning are external. No changes to default state locations, trust anchors, channel selection or other platform behavior. A packaged update must distinguish an AppImage from package-manager ownership; never adapt Windows in-place file replacement to a mounted image. Use the [package contract](../../../../specs/configuration-and-storage.md#linux-distribution-and-update-metadata) and [update handoff](specs/update.md). Package one verified set of executables per channel; CI must not sign a client that fails the channel-key check. Keep platform installation and restart logic with Desktop. Any incompatible dependency or protocol change needs review first.

### AppImage recovery (2.5)

The approved policy is to keep the previous version, not to infer a successful display from GPUI frame callbacks or add a second prompt. Reserve the parent and running image before closing the initiating window. Keep the original mount alive through the transaction. Sync the signed manifests, outer path and both images around atomic exchange. The replacement acknowledges its verified startup and window creation, not presentation. Keep maintenance through safe rollback or the bounded startup decision, but not through recovery housekeeping.

Publish the displaced image in a private sibling directory keyed by the installed inode, without replacing any existing entry. Bind it to the actual path, directory, image identities and signed release pair. On the next confirmed upgrade, retire only the authenticated predecessor of the exact baseline, with the new recovery generation already durable and rechecked. Missing acknowledgement, conflicting locks, damaged evidence or interruption can leave more than one generation. No startup scavenger. The [offline verifier and recovery procedure](../../../../guides/development.md#recover-a-linux-appimage) do not depend on Desktop rendering or roll back stored data.

## 6. Verification and documentation impact

See [tasks](tasks.md). Keep current architecture and contracts accurate for implemented boundaries without claiming unverified platforms. Native Linux compilation, actual compositor input, terminal and agent interaction, microphone consent and two-device LAN evidence are distinct gates. Coordinate with existing remote, speech and Windows update work without changing their lifecycle.
