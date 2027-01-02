# Development

> Status: Current
> Authority: Repository development workflow. User-facing installation and update instructions remain in the root [README](../../README.md).

Windows and PowerShell are the primary development environment. Run commands from the repository root unless a command changes directory explicitly.

## Changing native agent integrations

Apply [observer-first execution](../architecture.md#observer-first-execution). When reviewing an error path, ask: **Could the agent still be working? Could it already have received this input?**

- If a CLI adds an unfamiliar event, show a generic description or a compatibility warning and keep reading. If the event might affect a decision, wait for matching evidence rather than assuming approval or completion.
- If saving history fails after a send, retry the local write. Do not resend the prompt to rebuild history: the agent may already have acted on it.
- If a turn runs long or goes quiet, report elapsed time and keep Stop available. Silence alone does not justify killing the process or starting a replacement.

For confirmed link loss, follow the [recovery contract](../specs/runtime-and-adapters.md#observation-and-link-recovery). Use the [adapter admission checklist](../specs/agent-admission.md) to verify that the original process survives observation faults and the next safe input reaches it exactly once.

## Prerequisites

Install Git and Rust/Cargo. To run DSH, follow the [DSH ACP installation guide](dsh-integration.md).

The Pi frontend requires the official Pi runtime on `PATH`:

```powershell
npm install --global @earendil-works/pi-coding-agent
```

See [prompt queues](../specs/interaction-and-sessions.md#prompt-queues) for the controls currently exposed by the session service.

Initialize the pinned desktop dependency before resolving workspace packages, including in a new Git worktree:

```powershell
git submodule update --init --recursive
```

## Install from source

Run `cargo dev` from the repository root to install or upgrade `e` and `e-server` together from the current checkout. It is an alias for `cargo install --path crates/e-agent --locked`.

Before upgrading, let active work finish, close `e` and Desktop, and stop any running `e-server`. If `cargo install --list` shows `e-server` as a separately installed package, run `cargo uninstall e-server` first to avoid a binary name conflict.

Upgrade the CLI, Desktop and their sibling `e-server` binaries together. `cargo dev` does not update Desktop. For a development checkout, run `cargo build --locked -p e-agent -p e-desktop --bins` and launch from the same build directory. If you see `incompatible session protocol`, check for an older running service or a stale sibling binary before restarting. [Local IPC](../specs/runtime-and-adapters.md#shared-session-ipc) rejects mixed versions before any request; keep the existing state directory.

## Build and run

The workspace default is `e-agent`. Build both product binaries (`e` and `e-server`, with `.exe` on Windows) before using `cargo run`; that command alone only builds `e`. Interactive startup requires the compatible sibling server or an already-running compatible service.

```powershell
cargo build -p e-agent --bins
cargo run                 # Pi by default
cargo run -- --agent dsh
cargo build --release -p e-agent --bins
cargo build --release --features tracy
cargo build --release --no-default-features # omit GPU highlighting; keep grammar-based highlighting
```

`e --agent codex` and `e --agent antigravity` select the backend for a detached conversation. The first eligible send starts the installed Codex app-server or `agy acp` with native authentication and the [interactive full-access default](../specs/runtime-and-adapters.md#interactive-launch-permissions). Use these sessions only in an environment where the agent may run commands without confirmation. Use `--cwd <dir>` and, if discovery fails, `--executable <absolute path>`. The UI supports ordinary text input, a `/model` picker for the next send's agent, provider and model, a separate `/effort` picker for that model's supported levels, and scrollable review of supported native approvals. See [prompt queues](../specs/interaction-and-sessions.md#prompt-queues) for delivery and handoff behavior.

For Claude Code, install a qualified native release listed in the [adapter contract](../specs/runtime-and-adapters.md#claude-code-native-binding), then run `e claude`. If `claude` is not on `PATH`, provide `--executable <absolute path>` or set `EAGENT_CLAUDE_EXECUTABLE`. Authenticate outside e with Claude Code, or configure the native gateway environment before starting the service. e does not install or update the CLI; the packaged clients and service must match.

`e cursor` selects the separately installed [Cursor Agent CLI](https://github.com/agentclientprotocol/registry/tree/main/cursor), not Cursor IDE or Grok Build. Use the native Cursor CLI to authenticate outside `e`. The first eligible send starts ACP. Full access (the default) can automatically trust the working directory of a new local conversation when its original controller sends. Check the directory before sending, or use Manual or Automatic for a **Trust and send** review. Cursor remembers trust and may extend it to subdirectories. Press Enter or Esc to cancel without sending. Without `cursor-agent` on `PATH`, use `--executable` or `EAGENT_CURSOR_EXECUTABLE` with an absolute path. On Windows, point to `cursor-agent.cmd` in the official package or installation, and keep the shipped runtime next to its package entry point. Cursor is not bundled. An already-running service may need restarting to pick up environment changes. See [Cursor native bindings](../specs/runtime-and-adapters.md#cursor-native-binding) for model and control limits.

Use `e history list` to find application history IDs, `e history read <id>` to read captured records, `e history index <id>` to publish a bounded local index with readable records, and `e history pending <id>` to inspect unresolved delivery metadata. `e history guidance <id>` prints optional reference instructions for manual use with an agent that already has access to the index and its parts. Supply the same `--state-dir <absolute path>` prefix used when starting the application, if any. These commands do not read a native session, change permissions, or submit model work.

In the TUI, use `/resume` to search recent e conversations in the current workspace and its Git worktrees, and subscribe to the selected conversation. From the shell, use `e resume` to list recent conversations and `e resume <e-id>` (also `--resume` or `-r`) to reopen one in its saved workspace. This restores only application data; a native session ID or file is not accepted. New and reopened panes do not start a backend until an eligible send. Use `e --help` for launch options and application maintenance commands.

## Linux x64 development

The native GNU/Linux port is under qualification, not a published distribution. Build on a local Linux filesystem from a checkout with Unix line endings and the pinned submodule. Use a current stable Rust toolchain, C/C++ build tools, CMake, pkg-config and development headers for ALSA, Fontconfig/FreeType, Wayland, X11/XCB and xkbcommon (including xkbcommon-x11). For native testing provide a Vulkan driver, an interactive desktop with a session bus and a working file chooser portal, a CJK font and input method. Correction key storage uses the session's Secret Service. Use Python 3 for isolated Pi peers.

```sh
cargo build --locked -p e-agent -p e-desktop --bins --features e-agent/lan
sandbox=$(mktemp -d)
export EAGENT_CONFIG_DIR="$sandbox/config"
mkdir -m 700 "$EAGENT_CONFIG_DIR" "$sandbox/project"
target/debug/e-desktop --build-info
target/debug/e-desktop --mock --state-dir "$sandbox/demo"
```

For live development, use `target/debug/e-desktop --state-dir "$sandbox/state" --cwd "$sandbox/project"` and `target/debug/e --state-dir "$sandbox/state"` from the same build. The [Linux defaults](../specs/configuration-and-storage.md#linux-environment-selection) are **not** isolated by Cargo. A state override does not isolate agent accounts, microphone, system keyring or clipboard. See [Linux checks](testing.md#linux-x64-checks).

For optimized local builds, use `cargo build --locked --release -p e-agent -p e-desktop --bins` (no LAN gateway), or add `--features e-agent/lan,e-desktop/preview` for Preview. Keep `e`, `e-server` and `e-desktop` together. The window app ID is `e-desktop`. Cargo does not build or pin speech engines automatically. Build the independent `tools/voice` workspace once per feature (`whisper`, `sensevoice`), stage the resulting `e-voice` binaries as `e-voice-whisper` and `e-voice-sensevoice` beside Desktop and set `E_WHISPER_SHA256` and `E_SENSEVOICE_SHA256` to the respective final file digests **when building Desktop**. Without these pins local engines cannot run. Raw Cargo builds have no update channel.

### Linux x64 packages

Use a native x86_64 GNU/Linux checkout. The [Linux workflow](../../.github/workflows/linux-desktop.yml) lists the Ubuntu 22.04 build packages. In addition to the headers above, provide Python 3.12+, libclang, curl, desktop-file-utils, ImageMagick (`convert`), squashfs-tools, dpkg-dev, RPM build tools, rpm2cpio and cpio. Run as an ordinary user. The first build downloads the pinned AppImage runtime and Sherpa static archive over HTTPS and verifies their SHA-256 hashes. Speech models are not part of the package.

```sh
python3 tools/package.py
python3 tools/package.py --variant preview
```

Look in `target/packages/linux-x64/{release,preview}/dist/` for the AppImage, DEB, RPM and `TUIONLY_` tarball. All four use the same native build. Local packages and **Actions → Linux desktop packages** dispatches have updates disabled, including Preview. See [package checks](testing.md#linux-package-checks) before installation. For published builds verify the [signed Linux metadata](../specs/configuration-and-storage.md#linux-distribution-and-update-metadata) and download hash first. Both local and published RPMs lack embedded OpenPGP signatures. `rpm -K` may report valid digests but missing signatures, or fail under a signature-required policy. The release job signs the Linux JSON with the channel's Ed25519 key, not the RPM. `SHA256SUMS` alone is not publisher authentication. Respect the system's package signing policy; the signed manifest does not satisfy a native RPM signature requirement.

**AppImage (preferred).** Keep the file on an executable local filesystem. Use a desktop with FUSE access and `fusermount` or `fusermount3`. The image uses the host glibc and C++ runtime, ALSA, Fontconfig/FreeType, Wayland/X11, XCB, xkbcommon and Vulkan stack; it does not ship GPU drivers, agents, a session bus or the desktop portal. On an Ubuntu 22.04 desktop check `libasound2`, `libfontconfig1`, `libfreetype6`, `libwayland-client0`, `libxcb1`, `libxkbcommon-x11-0`, `libvulkan1`, `xdg-utils` and `xdg-desktop-portal`. Use one image at a time:

```sh
chmod +x ./e-desktop-*-linux-x64.AppImage
./e-desktop-*-linux-x64.AppImage --build-info
./e-desktop-*-linux-x64.AppImage --cli --help
./e-desktop-*-linux-x64.AppImage --server --help
./e-desktop-*-linux-x64.AppImage
```

The image includes `e-desktop.desktop` and its icon for an AppImage integrator. Without integration, run it directly. If FUSE is unavailable, use `--appimage-extract` in an empty private directory and launch `./squashfs-root/AppRun`; retain the whole tree for the sibling service. To remove, close both clients and the service, undo any launcher integration and delete the image or extracted tree.

**System packages.** Choose one format and channel. From the directory containing a single candidate run `sudo apt install ./e-desktop-*-linux-x64.deb` or `sudo dnf install ./e-desktop-*-linux-x64.rpm`. Launch **e Desktop** from the application menu or run `e-desktop`, `e` or `e-server` from `/usr/bin`. Check for older executables earlier on `PATH`. Close both clients and stop the idle service before upgrading with the same manager. Remove with `sudo apt remove e-desktop` or `sudo dnf remove e-desktop`; substitute `e-desktop-preview` for Preview. These packages conflict because they own the same paths. For application 0.5.0 the [package versions](../specs/configuration-and-storage.md#linux-distribution-and-update-metadata) are `0.5.0-1` (Release), `0.5.0~preview-1` (local Preview) and, for example, `20261219.10+0.5.0-1` (tagged Preview). An old `0.0-1` local Preview upgrades normally. Rebuilding the same local version does not increment its revision; use the manager's reinstall action for that case. Removing or switching packages does not delete or isolate XDG settings, models, history or external credentials.

#### Recover a Linux AppImage

If the updated window is black, use a terminal. A normal in-app update keeps the original executable next to the current image in `e-desktop-previous-<current file inode>/previous.AppImage`. The next confirmed upgrade can rotate that backup. Do not move, edit or run the retained file in place. No display, network, service or administrator access is needed to verify it. Use the original absolute path to the **current** AppImage you trust, not an extracted tree or a file found by searching for backups.

Finish work and close clients normally. Do not force a busy service to exit. With the machine offline, run the following in a fresh shell (GNU coreutils and Python 3). The verifier checks the installation binding, both signed manifests and both image hashes. The script copies the verified version into a new private directory and checks the copy before making it executable. It never replaces the current image.

```sh
set -eu
umask 077
image='/absolute/path/to/current.AppImage'
info=$("$image" --verify-previous-appimage)
printf '%s\n' "$info"
previous=$(printf '%s' "$info" | python3 -c 'import json,sys; print(json.load(sys.stdin)["path"])')
expected=$(printf '%s' "$info" | python3 -c 'import json,sys; print(json.load(sys.stdin)["sha256"])')
rescue=$(mktemp -d "$HOME/e-recovery.XXXXXXXX")
restored="$rescue/Desktop.AppImage"
cat -- "$previous" > "$restored"
test "$(sha256sum < "$restored" | cut -d' ' -f1)" = "$expected" || exit 1
chmod 700 "$restored"
"$restored" --build-info
mkdir "$rescue/config" "$rescue/state"
EAGENT_CONFIG_DIR="$rescue/config" "$restored" --state-dir "$rescue/state" --mock
```

Check the version and the demo window. To use the recovered executable, keep that copy and repeat the last command without `--mock`. This starts with separate settings and state. **Restoring an application is not a data rollback.** Do not point an older service at a newer data store without confirming compatibility and making a separate backup. Config and state overrides do not isolate external provider accounts.

If the current image cannot run even the verifier, verification fails, or an update was interrupted, stop. Keep the current file, [recovery directories and signed evidence](../specs/configuration-and-storage.md#linux-distribution-and-update-metadata), including hidden `.e-update-*` directories and any `outcome.txt`. An unfinished exchange can leave the candidate rather than the original under a staging name. Do not guess which file to launch. Use an independently trusted distribution of the required version if the local copy cannot be authenticated.

## Apple Silicon macOS

Use macOS 14 or later on arm64 with Xcode (including `metal` and `metallib`), Rust, CMake and Python 3.12 or later. Run from the repository root:

```sh
git submodule update --init vendor/yummy-gpui
cargo build --locked -p e-agent --bins -p e-desktop --bin e-desktop
target/debug/e-desktop --mock
```

Run `target/debug/e pi` or `target/debug/e-desktop` for a live session. Both need the sibling `e-server`. They share an [isolated development environment](../specs/configuration-and-storage.md#macos-environment-selection), not the installed app's state. Finder launches do not source interactive shell profiles; install agents in a [discoverable location](../specs/runtime-and-adapters.md#host-discovery-and-process-ownership).

For the native DMG layout, install the pinned Finder metadata tools in a virtual environment:

```sh
python3 -m venv target/macos-packaging
source target/macos-packaging/bin/activate
python3 -m pip install --only-binary=:all: --require-hashes -r tools/macos/requirements.txt
```

Run `python3 tools/package.py` to build both speech helpers, the CLI pair and Desktop. Add `--variant preview` for an optimized Preview DMG with the device entry or `--variant debug` for Debug. The local macOS compatibility command `python3 tools/macos/package.py` accepts `--preview` or `--debug`, never both; these overrides are unavailable to publication jobs. `--helpers-dir DIR` can reuse trusted arm64 helpers locally. The packager signs helpers before embedding their digests and verifies the extracted CLI and mounted DMG. Find the CLI tarball, app and DMG under `target/packages/macos-arm64/<variant>/`. Local Release and Preview use the [Desktop package timestamp](#local-desktop-package-timestamp) in the DMG filename only, not in the app bundle version or CLI tarball name. Install the whole app for microphone access, or extract both CLI binaries together. Local and manual **macOS packages** builds use ad hoc signatures, not notarization.

## Windows speech engines

Use the Windows package below to test local dictation. Packaging [builds both CPU helpers](../../tools/distribution/voice.py) and pins their SHA-256 digests in Desktop. Keep the two `e-voice-*.exe` files alongside that client. No separate engine release or signing step is needed. A plain Cargo build does not bundle helpers; cloud transcription remains available. Models are downloaded on demand in Voice settings.

## Native desktop (Windows)

For UI changes, follow the [desktop style guide](desktop-style.md) and check the result with the fixtures below. Run `cargo run --locked -p e-native-ui --example components` to explore the [native gallery](../../crates/e-native-ui/examples/components.rs). It uses the application's controls and bundled presets without starting the service or saving settings. Open **Control states** to exercise step limits, disabled switches and a draft-dependent action. Try the bundled presets, 75–200% zoom, both languages and reduced motion, then check the same controls in the desktop mock for focus and layout interactions.

Open the [daylight palette generator](../../tools/desktop-palette/index.html) directly in a browser. Its default settings reproduce the [Desktop Light colors](../../crates/e-desktop/assets/themes/light.toml). Adjust the sliders, review the contrast pairs and export TOML to replace that asset. Rebuild Desktop to check the result. Do not use [desktop-theme.toml](../specs/configuration-and-storage.md#desktop-theme) to change just Light: user overrides apply to every preset.

Declare new GPUI icons in [`define_icons!`](../../crates/e-native-ui/src/icons.rs) and use `Glyph::Name` instead of `IconName::Name` so the desktop binary embeds the SVG.

On Windows, run binaries directly from Cargo's output directory for an [isolated development environment](../specs/configuration-and-storage.md#windows-environment-selection). This applies to `cargo run` and `target/release` as well as `target/debug`. Despite its name, `cargo dev` installs into Cargo's bin directory and uses production data. Copying executables out of a Cargo profile directory also loses development detection.

Build the client and a compatible sibling service from the same checkout. The default executable remains the terminal client. Desktop is not part of `cargo dev` or the two-binary release archive.

```powershell
cargo build --locked -p e-agent -p e-desktop --bin e-server --bin e-desktop
.\target\debug\e-desktop.exe                   # live, shared local service
.\target\debug\e-desktop.exe --mock            # bundled examples, no service
.\target\debug\e-desktop.exe --fixture .\crates\e-desktop\src\demo.json
```

In `--mock` or an ordinary `--fixture`, click the composer microphone to preview dictation with simulated levels and partial text. Click again to see the transcription state for two seconds, or press Escape to cancel. This preview never opens the microphone, calls a recognizer or changes the draft. Use the dedicated correction fixture below to exercise insertion.

In Debug or Preview, click the Projects globe in `--mock`, or run `.\target\debug\e-desktop.exe --fixture .\crates\e-desktop\fixtures\devices.json` to open **Devices** directly. Compare a connected host with an offline one, add or remove a project, reconnect a host and toggle **Show fingerprints**. Choose **Connect** to browse nearby devices. All device changes are simulated in memory; the demo does not connect to a host or load remote conversations.

Set `"observer": true` on a session in a copy of a fixture to open it read-only. Click **Take control** to restore its composer without contacting a server.

Run `.\target\debug\e-desktop.exe --fixture .\crates\e-desktop\fixtures\approval.json` to preview a pending command review. Click Deny or Allow once to dismiss it. Neither choice runs the command. Restart the fixture to repeat. To try a longer request, edit a copy of the fixture and add lines to the command value; use Up/Down or Page Up/Page Down to review it.

To compare attachment styles in the fixture, toggle rotation and badge alignment in Settings > Appearance > Attachments. Check both the editor and a sent message. Hover moves the existing texture without changing the card angle.

With fresh desktop state, `--mock` opens **图片预览** (image previews) and a build report with a table and line chart. The image demo simulates six live reads using bundled illustrations. Send a number from `1` to `6` for a new gallery, `errors` to mix a valid image with missing and oversized files, or `unload` to push older images out of the retention window. Scroll back to check that only the tool rows remain. Open the code and formulas conversation for a flowchart or the build breakdown conversation for a pie chart. To try a different scenario, copy the JSON file, edit its sessions and pass the new path to `--fixture`. IDs must be unique. Mock replies are local and last only for this process. A service error never selects mock mode. Use `--state-dir DIR` for a separate desktop layout and service store, and `--cwd DIR` for the default project directory. A separate state directory does not isolate native credentials or change the shared `config.toml` location.

Live sends use the same [native launch permissions](../specs/runtime-and-adapters.md#interactive-launch-permissions) as the terminal. Review the project and selected agent before sending. Use the native CLI for sign-in. The desktop model picker reads the shared startup route, model marks and cached or attached agent catalogs. On a fresh install a backend's default route may be the only available choice. Non-binary agent questions require opening the conversation in `e -r` and taking control there.

For local conversations, the composer’s `+` picker, file drops and clipboard imports create [indexed local references](../specs/interaction-and-sessions.md#desktop-attachments), not file uploads. The Help menu lists desktop gestures. Use File to add a project or refresh the conversation list, and View to restore the default workspace. Run `cargo test --locked -p e-desktop` for layout, Preview and isolated service checks.

### GPUI DevTools

To inspect the mock desktop, run either command from the repository root:

```powershell
# Stock GPUI inspector
cargo run --locked -p e-desktop --features devtools -- --mock

# Skip passive overlays when picking elements
python tools/prototypes/gpui-picker.py
```

Both commands open DevTools automatically. Press `Ctrl+Alt+I` (`Cmd+Option+I` on macOS) to toggle the panel. Hover over an element to highlight it, then click to lock the selection and inspect its source and box model. Click the picker icon to select again. While picking, scroll up to reach elements behind an overlay.

The [picker script](../../tools/prototypes/gpui-picker.py) patches a copy of `gpui-pre` in `target/gpui-pre` so transparent, noninteractive overlays such as the notification layer no longer intercept selection. The Cargo override applies only to that run and leaves the registry cache untouched. Standard Release and Preview packages neither enable `devtools` nor apply the patch.

### LAN workspaces

Use matching live Debug or Preview Desktop and `e-server` builds on two devices running Windows or Apple Silicon macOS. The Debug and Preview packager variants include LAN; for a raw Cargo build, add `--features e-agent/lan` when building the service. Stable does not provide LAN workspaces. Use separate test state directories and disposable projects. The globe beside Projects opens device management. On the execution host, open **Share this PC**. Review **Shared projects**, check the suggested private IPv4 address and choose a free UDP port before turning on **Allow LAN connections**. If the host has multiple interfaces, enter the address on the intended network. Shared agents can execute commands with the host user's permissions. Only share with devices you trust.

Generate a one-time code or set a custom password under **Share this PC** and share it privately with the visitor. On the visiting desktop, open **Connect**, select a discovered host or enter its address manually, then enter the secret and choose temporary or remembered access. On the host, review the device, requested persistence and execution risk in the connection request modal. Choose **Ignore**, **Allow** or **Deny and block**. Manage blocked visitors under **Blocklist**. On the visitor, expand the admitted host under **Devices** to add a project. Use device details to inspect fingerprints when needed. See [remote workspaces](../specs/interaction-and-sessions.md#remote-workspaces) for control and disconnect behavior.

**macOS device identity.** On first LAN use, `e-server` automatically creates or reopens the [identity files](../specs/configuration-and-storage.md#execution-host-bookmarks). It never accesses the LAN Keychain item. Macs that used only Keychain receive a new fingerprint; forget the old device on its peers and pair again. The private key is **unencrypted**. Processes running as you and anyone with access to an unprotected backup may be able to impersonate your device.

Discovery uses UDP broadcast on port 47621. If broadcasts are blocked, use the explicit host address and port. Check the firewall rule for the chosen private network and UDP port. Do not expose the listener to the Internet. Neither hidden fixtures nor loopback verify two-device discovery, routing or firewall behavior.

### Hidden Windows fixtures

For an offline LAN approval in Debug or Preview, set `devices` to `request` in a fixture object with a `sessions` array. This shows a remembered-access request above the workspace. Use `manage` for a temporary request above Devices. Decisions affect only the running fixture and do not issue system notifications.

Use an interactive Windows desktop with DirectX. Build only the client with `cargo build --locked -p e-desktop --bin e-desktop`. Launch it with redirected stdin and stdout. Pick `--mock` or substitute `--fixture FILE` to load custom sessions. The default [layout](../specs/configuration-and-storage.md#desktop-state) is temporary. Pass `--state-dir DIR` to reuse it.

```powershell
@(
    '{"op":"wait","ms":300}'
    '{"op":"screenshot"}'
    '{"op":"quit"}'
) | .\target\debug\e-desktop.exe --hidden --mock
```

For interactive acceptance, use the [project skill](../../.agents/skills/desktop-hidden-test/SKILL.md) and its [Node launcher](../../.agents/skills/desktop-hidden-test/scripts/desktop.mjs). Keep the same process alive while inspecting frames. Avoid desktop capture tools that show a hidden window to read it. See the [isolation contract](../specs/interaction-and-sessions.md#hidden-desktop-fixtures).

To replay two visual checks after building the client, run `node .agents/skills/desktop-hidden-test/scripts/scenarios.mjs` from the repository root with FFmpeg on PATH. The [script](../../.agents/skills/desktop-hidden-test/scripts/scenarios.mjs) uses the default 1200 × 800 logical layout and prints a fresh output directory under `target/`. Inspect the numbered PNGs in order. A successful exit checks input delivery and window isolation, not the visual results.

- [Preview privacy](../../crates/e-desktop/fixtures/preview-privacy.json): the example configuration starts masked with no copy button. Clicking reveals the synthetic value and copy button. Selecting the Cargo row shows its version; returning to the protected row hides the details again.
- [Sidebar agents](../../crates/e-desktop/fixtures/sidebar-agents.json): compare a working parent with a session running only child tasks. Select the second session. Check the shared selection background, three worktrees and retry indicator. Hovering Keyboard replaces `fix/keyboard` with its action; moving away restores the branch.
- [Dictation correction](../../crates/e-desktop/fixtures/dictation-correction.json): enable correction in Settings → Voice Input, try the synthetic connection test, then dictate over a selection. No text enters the draft until correction finishes. For fallback, change the fixture’s `dictation` value to `failure` or `timeout`. Edit the draft, move the caret and dismiss a picker with Esc during recording. Switch chats, immediately start a second recording and verify the first result appears only in the original draft. Cancel the second recording with Esc and verify it inserts nothing. This fixture simulates a final recognition event without opening the microphone; no fixture uses the network or credential store.

Read the initial line with `"event":"ready"` before sending commands. It reports `pid`, `hidden`, `width`, `height` and `scale`. Write one UTF-8 JSON object per line (up to 64 KiB including the newline). Read one line per request. Success includes `"ok":true`. Command errors include `"ok":false` and an `error` message. Startup and transport failures exit with a nonzero code. Diagnostics go to stderr. Treat input success as dispatch and check the next frame for the intended result.

| Example request | Effect |
| --- | --- |
| `{"op":"status"}` | Check that the window is hidden and its UI thread has no native focus or mouse capture. Read current client dimensions and scale. |
| `{"op":"screenshot"}` | Render a fresh PNG. Read the returned absolute `path` and remove that temporary file when done. |
| `{"op":"resize","width":1080,"height":760}` | Request a client size in physical pixels. Each dimension accepts 1–4096. Windows may constrain it. Use the returned size. |
| `{"op":"move","x":120,"y":300}` | Hover at a point in the latest full-size PNG, relative to the top left. |
| `{"op":"click","x":24,"y":22}` | Click once with the left button. Optional fields include `button` (`left`, `right`, `middle`), `count` (1–3) and `modifiers` such as `{"shift":true}`. Boolean modifier names are `control` (or `ctrl`), `alt`, `shift`, `platform` and `function`. |
| `{"op":"drag","x":275,"y":425,"to_x":335,"to_y":425}` | Drag with the left button between two points inside the client. |
| `{"op":"scroll","x":620,"y":350,"dy":350}` | Scroll at the point by signed pixel deltas. Positive `dy` scrolls up. Optional `dx` defaults to zero. |
| `{"op":"key","key":"ctrl-k"}` | Press and release a GPUI key or chord, such as `escape` or `shift-enter`. |
| `{"op":"text","text":"表格"}` | Send Unicode text to the focused editor. This bypasses native IME composition. |
| `{"op":"wait","ms":250}` | Advance frames for 0–10000 ms to allow transitions and asynchronous updates to settle. |
| `{"op":"quit"}` | Acknowledge and exit. Closing stdin also exits. |

### Local Windows packaging

Install Python 3.12+, Visual Studio x64 C++ tools with the Windows SDK, CMake and libclang. Setup uses Inno Setup 6.7.4. Use `--compiler PATH` if ISCC is outside PATH and the default install directories, or `--portable-only` to skip Setup.

```text
python tools/package.py
python tools/package.py --variant preview
python tools/package.py --variant debug
```

Find `app/e-desktop.exe` and `dist/` under `target/packages/windows-x64/<variant>/`. Release (default) and Preview are optimized and include Setup and a portable ZIP. Debug skips Setup. The two installers use separate installation folders, shortcuts and uninstall registrations. PATH is opt-in. Exit bundled programs before rebuilding or reinstalling. Extract the entire ZIP outside the build tree before using private portable storage. Both variants use the [same production configuration, state and compatible service](../specs/configuration-and-storage.md#windows-environment-selection) unless you set overrides or [opt into portable storage](../specs/configuration-and-storage.md#portable-windows-storage).

`e-desktop --build-info` emits one JSON object (`version`, `variant`, `capabilities`, `channel`, `previewTag`, `updateTrust`, `updateKeySha256`, plus `localPackageTime` for stamped builds) on stdout and exits without loading application state. On Windows, capture stdout, for example with `.\app\e-desktop.exe --build-info | ConvertFrom-Json`. Debug assertions identify Debug; optimized builds are Release unless built with the opt-in `e-desktop/preview` feature. Preview enables `device-entry` and, on Windows x64, `local-update` (the local directory selector). Include new capabilities in the build identity and package validation. A direct capability opt-in is still reported and is not accepted as a public Release.

The speech build caches the verified Sherpa archive and Cargo outputs in `%TEMP%/ev-desktop`; set `E_VOICE_TARGET_DIR` to choose another short path for MSBuild. Local packages have `channel: disabled`. Stable candidates use `stable` before publication. Preview builds use `preview`. The offline Windows update rehearsal also sets `previewTag`. Windows publication validates the selected signing public key fingerprint, even after component reuse, and checks the executable against its `builtVersion`, which can differ from the release version.

### Local Desktop package timestamp

The packager captures the machine's local time once per local Preview or Release package. It appends `-YY.MMDD.HHMM` to the existing version label in Desktop artifact filenames, for example `e-desktop-0.5.0-preview-26.1228.1235-windows-x64-setup.exe`. Windows Setup, the portable ZIP and the macOS DMG use the same convention. The build displays that same timestamp in the [title bar and Settings](../specs/presentation.md#desktop-update-settings). CLI archives, Debug packages, installer and bundle versions, channels, tags and release artifacts are unchanged.

### Offline Windows update rehearsal

From a native Windows x64 checkout with the packaging prerequisites, build a fresh portable demo outside the checkout:

```powershell
python -m pip install -r tools/distribution/requirements.txt
python tools/windows/update_rehearsal.py --out G:/demo/e-update --target-dir G:/demo/rehearsal-cargo
```

Use a fresh output directory and a dedicated Cargo target. To reuse trusted packaged speech helpers without rebuilding them, add `--helpers PATH/TO/APP`. The generator creates a fresh signing key, embeds only its public part in two optimized `update-rehearsal` Desktop builds, and signs the baseline and feed with the usual Windows release formats. It does not start a window or generate a production package. Add `--full` to include changed CLI and service executables and exercise the full archive. Add `--fail-probe` with `--full` to sign an unlaunchable candidate service and exercise startup rollback.

Double-click `Start.cmd`. The title bar displays the active Preview tag. Click the circular download arrow after **Help** to copy the package. When it turns green, click it again to open the verified version menu. Choose **Restart and update** with no conversations open, or choose whether to reopen the open conversations. Check that the new tag appears and the update button is gone. For `--full`, check that the menu announces the local-service restart and compare the installed binary digests to the signed target. For `--fail-probe`, check that Desktop reopens at the original tag, reports rollback, and the installed file digests match the baseline. In client-only mode, close the app and use `Reset.cmd` to restore the original Desktop executable without removing private settings or history. For another full-bundle run, copy the pristine directory before starting; never point this build at a personal installation or state directory. The demo uses private portable roots and disables agent discovery via its own config. The normal Preview directory switch uses that build's own pinned publication key, not the rehearsal key. For hidden acceptance, initialize the test copy's portable config with the bundled `e.exe history list`, copy the two `seed` config files into `app/data/config`, and run its Desktop with `--hidden --update-dir PATH/TO/FEED` over the [hidden JSONL protocol](#hidden-windows-fixtures). This uses the live driver; no fixture substitutes for the updater or the service. A restarted process may need a new capture session.

## Static desktop demo

Use Node.js 22.12+ and npm from a repository checkout. The [homepage](../../website/src/main.tsx) and [interactive replica](../../website/replica/src/DesktopReplica.tsx) share one Vite project. You do not need Cargo, the GPUI submodule, a running agent or `e-server` to work on the site.

From the repository root, install the locked dependencies and start the development server:

```sh
cd website
npm ci
npm run dev
```

Open the local URL Vite prints. Changes to the React components and CSS appear without a manual rebuild. Stop the server with Ctrl+C. Run `npm ci` again after switching to a different lockfile.

Open `/settings-demo.html` on the same server for the [standalone settings reference](../../website/settings-demo.html). It starts in General. Edit the `desktop-style` block in that HTML file to tune the shared layout and Ferra palette. Close Settings to see how the choices affect the sample workspace. The globe beside Projects opens the LAN preview. For a specific scene append `#connect`, `#share`, `#devices`, `#blocked` or `#request` to the URL. Reload to discard changes. Service actions, downloads, connections, sharing and updates are simulated in memory. Local font discovery requires an explicit request and browser permission. The native application does not embed this page.

Open `/mobile.html` on the development server for the [iPhone prototype](../../website/mobile.html). It starts in chat. Use the desktop scene links or append `#connect`, `#devices`, `#catalog`, `#history`, `#working`, `#approval`, `#preview` or `#models` to inspect another screen. In `#working`, hold the send button for Stop or enter a draft and hold it for AfterTurn. The prototype explores visual changes independently of the native visitor. Narrow windows show the app without the phone frame. Pairing, messages and attachments are simulated in memory. Use dummy values only. This page is not part of the production build.

To check the production build, stay in `website/` and run:

```sh
npm run build
npm run preview
```

The build type-checks the site and writes static files to `website/dist/`. Preview serves the last build, not the source tree. Rebuild after edits. Deploy the **contents** of `dist/` together, including `assets/` and `licenses/`, over HTTP(S). Asset URLs are relative, so a subdirectory works. Opening `index.html` directly from disk is not supported. Commit [package.json](../../website/package.json) and its lockfile together, not `node_modules/` or `dist/`.

Verify the Tide cover and playback controls at wide and narrow sizes. Scroll down to the demo and again to product details, then reverse the sequence. The cover’s plus button opens details directly. Check that each entry shows the matching measurement or example. Open Workspace Bot from Details, follow a session from Status and return to the Bot tab. Try assigning a task, reading a report and downloading a sample attachment. The public demo simulates the work in memory. Scrolling inside a conversation or preview should not change scenes until a new gesture at its boundary. Re-enter the demo to check that drafts survive. The homepage, downloads and embedded replica offer Simplified Chinese, English, French, Japanese, German, Spanish and Korean. The site picker and replica Settings → General share one saved preference. The bundled conversation fixtures use Chinese on a Chinese site and English otherwise. Check that switching languages updates interface text without resetting drafts or changing user messages. Try preview masking in General and switch themes and activity layouts in Appearance. The homepage exposes a subset of the standalone settings reference. Open **Parallel agent checks** to try the nested worktree rows and the masked example. Click the blocks to reveal the sample, then select another tool and return to check that the mask is back. Reloading resets the simulated workspace but preserves explicit display preferences when browser storage is available.

Open Download from the cover, demo and Details. Check the detected platform, switch between desktop and terminal packages, and compare links and copyable commands against the selected GitHub release. Package-manager commands apply to the current stable channel only. Older versions can lack a platform; Preview appears only for published preview builds with recognized assets. Block the GitHub API to check the labeled fallback, then retry with network access. Escape should dismiss the dialog without navigating away.

Open **Error message folding** in the replica or in the native `--mock` to compare a short error, a long plain-text error, and an HTML response. Expand the HTML error to inspect or copy the literal response, then collapse it to check the HTTP summary.

The build reads the [Chinese](../../crates/e-desktop/src/demo.json) and [English](../../tools/record-desktop/demo.en.json) samples and desktop assets directly from the checkout. Keep session IDs, task IDs and item order aligned across both files so selections survive language changes. Both files ship to visitors; keep their contents public-safe. See [static demo boundaries](../architecture.md#static-desktop-demo).

## Pi workflows

Sign in and out using the native agent CLI (for Pi, run `pi` and use its `/login` or `/logout`). `e` uses the native agent's credentials without managing them. Reopening an e conversation is not a native fork or clone. See [interactive availability](../specs/interaction-and-sessions.md#interactive-availability) for the controls not exposed by the service.

## Dependencies

Cargo uses the official crates.io registry. Add dependencies to the owning package manifest:

- Shared timing, settlement and recovery rules: `crates/e-agent-kernel/Cargo.toml`
- Agent-specific code: `crates/adapters/e-adapter-<name>/Cargo.toml`
- Shared process and protocol support: `crates/e-agent-adapter/Cargo.toml` and `crates/e-agent-acp/Cargo.toml`
- Session service and adapter composition: `crates/e-server/Cargo.toml`
- Application composition, effects, and executable targets: `crates/e-agent/Cargo.toml`
- Headless contracts and worker infrastructure: `crates/e-runtime/Cargo.toml`
- Execution host selection and headless client: `crates/e-client/Cargo.toml`
- Shared highlighting and key bindings: `crates/e-frontend/Cargo.toml`
- Terminal state or rendering: `crates/e-tui/Cargo.toml`
- Storage, offline maintenance and worktree tracking: `crates/e-agent-store/Cargo.toml`
- Shared GPUI controls, assets and rich content: `crates/e-native-ui/Cargo.toml`
- Desktop application: `crates/e-desktop/Cargo.toml`
- [iOS visitor and device builds](mobile-ios.md): `crates/e-mobile/Cargo.toml`

The workspace manifest defines the shared `vendor/yummy-gpui` path dependency.

Commit the root workspace `Cargo.lock`. The legacy vendoring script (`tools/vendor-crates.mjs`) is retired; do not depend on it.

## Release

Release binaries from a clean checkout. The release check requires all workspace packages to share a version and disable Cargo publishing. Set `publish.workspace = true` in new packages to inherit `publish = false` from the workspace, and use path dependencies for internal crates. Verify [installation and release assets](testing.md#release-assets-and-package-archives) before tagging.

### GitHub binary releases

First push the exact candidate to `release/X.Y.Z` for [Rehearse Stable](../../.github/workflows/release-build.yml). The branch version must match every Rust workspace package version. The run checks runtime behavior and builds the Windows, Linux and macOS packages in parallel. Only after successful qualification, package checks and a local preflight should you push the protected `vX.Y.Z` tag. [Release](../../.github/workflows/release.yml) promotes that commit's verified packages, signs the manifests and publishes the draft. It never substitutes a fresh build for a missing or invalid rehearsal. Creating the protected stable tag also independently triggers [Publish Preview](../../.github/workflows/preview.yml) on the same commit. Stable neither waits for Preview nor depends on its result.

[Warm release caches](../../.github/workflows/warm-release-cache.yml) compiles dependencies, native clients, speech helpers and representative offline fixtures on `master` without running tests or invoking publication. Run it manually on `master` before rehearsal if caches have expired or the toolchain has changed. Rehearsals can save branch-scoped Rust caches for retries, even on test failure. Cached files never count as release evidence.

Stable and Preview release notes start with direct links to Windows Setup and portable ZIP, the Apple Silicon DMG and [Linux x64 AppImage, DEB and RPM](#linux-x64-packages). Use `TUIONLY_` archives for terminal-only installations. `UPDATER_` archives are not manual installers.

Each CLI archive contains both executables, the `e` README, the project license files, and the license notices for the embedded KaTeX fonts and gpu-lexer model. The builder extracts the finished archive and runs both executables with `--help`. The [Windows package workflow](../../.github/workflows/windows-desktop.yml) checks out the public pinned GPUI submodule and builds Desktop separately. Its installer and portable ZIP include both clients, the speech helpers, the service and app-local Visual C++ runtime. A client update ZIP includes the speech helpers but excludes the service and shared runtime; the full update ZIP includes all of them. The Windows x64 client checks its compiled channel against signed manifests by default (Stable via GitHub Latest, Preview via recent GitHub prereleases, both also via the official Gitee mirror). It can replace Desktop in place only when every companion and service file is unchanged and IPC matches. Otherwise install the full package manually after a clean shutdown. The updater does not modify Setup registration, PATH, licenses or user data. macOS does not use the Windows updater.

Rehearsals use the Stable update channel and public key, never its signing secrets. Windows verifies the previous signed Stable installer, seeds disposable history, upgrades in place, reinstalls and checks history, configuration and PATH. This requires an existing signed Stable release. When Developer ID is configured, rehearsal uses ad hoc macOS packages for smoke testing only. The protected tag signs helpers and builds clients against those signed helper digests before notarization. Never distribute rehearsal artifacts directly.

#### Gitee mirror

[The mirror](https://gitee.com/gloridifice/e-agent) defaults to `mirror-info`, a Gitee-only notice directing issues and pull requests to GitHub. Clone code with `git clone -b master https://gitee.com/gloridifice/e-agent.git`. The [sync workflow](../../.github/workflows/gitee-sync.yml) pushes only public `master` or the specified published tag, never the notice branch. It does not mirror submodule repositories.

Configure a dedicated `GITEE_TOKEN` with permission to push and manage releases in the `gitee-mirror` GitHub environment. Restrict environment access to protected `master`. Do not copy signing secrets or personal CLI credentials. After GitHub publication, both channels dispatch a separate workflow on `master` using the queue job's `actions: write` permission. Package channels do not wait for uploads. Check the dispatch step and the independent mirror run separately; rerun **Gitee mirror** from `master` with the published tag to repair missing assets, or leave it empty to sync code only.

For local repair, authenticate `gh` and `gitee` (gitee-cli-rs 0.2.3) and run `python -I tools/distribution/gitee.py --tag v0.5.3` from a full checkout. The script checks GitHub asset digests, uploads missing files unchanged and rechecks anonymous downloads, including existing files. A mismatch stops the run without overwriting. `SHA256SUMS` goes last. Monitor storage manually; no published attachment or historical baseline is automatically deleted.

#### Preview publication

Automatic Preview publishes only when there is no published Preview yet or the formal release commit strictly descends from the highest-numbered published Preview. It compares against the commit behind that Preview's Git tag, not the release's target hint. Matching, older and diverged commits are skipped with a reason. To publish manually without that ancestry requirement, select `master` in **Actions → Publish Preview → Run workflow**, or run `gh workflow run preview.yml --ref master`. Manual publication requires that exact branch but does not require branch protection. Ordinary pushes to `master` do not publish a Preview.

Both sources must match or advance the workspace version in the current Preview's signed Windows `preview.json`. A higher Preview number alone is not enough for Windows clients to upgrade. Automatic Preview skips a known downgrade with a reason; a manual downgrade fails. An unavailable or unverifiable baseline stops either source rather than being treated as a first release.

Both sources share one Preview queue and build Windows x64, Apple Silicon and Linux x64 from the triggering commit. They use their own UTC `preview-YYYYMMDD.N` tags and publish GitHub prereleases without moving Latest, refreshing stable package channels or changing Cargo versions. The signed manifests are `preview.json`, `preview-macos-arm64.json` and `preview-linux-x64.json`; Stable uses `latest.json`, `latest-macos-arm64.json` and `latest-linux-x64.json`. Each has a detached `.sig`. The metadata authenticates downloads; it is not an operating-system publisher certificate. macOS update checks still direct users to download a package; there is no automatic installation.

Before enabling Preview:

1. Treat everyone who can change the workflow on `master` as a potential Preview signer. Protect the branch if not all writers are trusted. Restrict creation of stable release tags to trusted maintainers or release automation. Restrict release tag deletion to trusted maintainers or release automation acting with explicit user authorization for the exact tag. The workflow's ref check does not replace repository rules.
2. In `preview-signing`, select only the `master` **branch** and Stable tag pattern `v[0-9]*.[0-9]*.[0-9]*` as a **tag** rule. The glob is not a version check: automatic publication also requires a protected tag matching the workspace version. Remove any former `dev/main` allowance, including from `macos-preview-signing` if configured. Require reviewer approval. Use a separate Ed25519 pair as below: repository variable `PREVIEW_UPDATE_PUBLIC_KEY` and environment secret `PREVIEW_UPDATE_PRIVATE_KEY`. Pass the Preview secret by name to the reusable publisher. Never put the private key in repository secrets. Keep `release-signing` restricted to stable tags with no branch allowance. Allow the publishing workflow's `GITHUB_TOKEN` to create `preview-*` tags; do not put Preview tags under the Stable tag creation rule.
3. Land the workflow and packager together on the default `master` branch before dispatching. Create new stable tags only from commits containing the new workflow. Let old Preview runs finish or cancel them before rollout; do not rerun the old publisher afterwards.

#### OS signing

Both channels publish unsigned Windows binaries and ad hoc signed macOS packages by default. SmartScreen or Gatekeeper may warn or block first launch. Check the source and `SHA256SUMS` before installation. No Authenticode signing is configured. To require Apple notarization, set repository variables `MACOS_SIGNING_MODE=developer-id` and `MACOS_IDENTITY` (the exact Developer ID Application certificate name including Team ID). Use `macos-signing` for Stable (stable tags only) and `macos-preview-signing` for Preview (the same ref rules as `preview-signing`). Configure `MACOS_P12_BASE64`, `MACOS_P12_PASSWORD`, `MACOS_API_KEY_BASE64` (the `.p8` key), `MACOS_API_KEY_ID` and `MACOS_API_ISSUER` as secrets in each signing environment, not at repository level. The [macOS workflow](../../.github/workflows/macos.yml) separates helper signing and final signing from compilation and smoke tests. Both signing jobs may require approval. In this mode publication requires notarization, stapling and Gatekeeper checks. Missing credentials fail the release, not a fallback to ad hoc. The legacy `MACOS_RELEASE_ENABLED=true` still selects Developer ID if no mode is set. Use `adhoc` explicitly to switch back.

Run `python -m pip install -r tools/distribution/requirements.txt` and `python -m unittest discover -s tools/distribution -t tools` for release checks. Local packaging does not need the signing library.

Before the first stable desktop tag:

1. Protect stable tags and the `release-signing` GitHub environment with reviewer approval. Generate an Ed25519 key pair offline. Set repository variable `UPDATE_PUBLIC_KEY` to base64 SPKI DER and environment secret `UPDATE_PRIVATE_KEY` to base64 PKCS#8 DER (single lines, not PEM). Keep the private key out of source, logs and build jobs. The signing step checks the key pair. Windows and Linux publication require Desktop to report the selected channel's pinned public key fingerprint. A Linux client without application-side trust support blocks publication; local packages do not exercise that gate. A key change needs a separately coordinated migration for existing clients.
2. Set repository variable `UPDATE_BOOTSTRAP_TAG` to the exact first stable desktop tag, for example `v2.2.0`, only when the previous stable release predates signed manifests. Remove it after publication. Missing or invalid prior metadata otherwise stops the release. Publish one stable tag at a time.
3. Review the signed release inputs before approving the signing environment. The Windows stable job compares each component's build inputs against the last stable signed `latest.json`. It preserves the revision and verified prior bytes of unchanged components. The client includes both `e` and `e-desktop`; both link the server library, so shared library edits can advance both revisions. The shared runtime DLL belongs to the service for replacement purposes. The package version identifies the release; `builtVersion` identifies the original component build.

The publish job alone uses repository write permission. It verifies the signature and package digests, generates release notes and `SHA256SUMS`, uploads a draft, downloads and checks its contents, then publishes. On failure inspect the draft; do not make an unverified draft public. For Stable, rerun the publication job with the same signed artifacts after removing a failed draft. Preview checks the workspace version, ancestry (for tag pushes) and the allocated number again, then claims a new tag at the built commit before creating the draft. A failed draft or upload may leave that tag reserved. Rerun all jobs to allocate a fresh number when one is already reserved or superseded; do not move the old tag. If a legacy untagged draft is visible only to the writer and blocks allocation, inspect and remove that unpublished draft before rerunning.

On a stable release page, select **View full changelog** below the version heading to expand the changelog.

Commit synchronized package versions and `Cargo.lock`. From that clean checkout, replace `X.Y.Z` below with the intended version. Use `gh` authenticated for the repository with Actions and repository variable read access.

```powershell
git push origin HEAD:refs/heads/release/X.Y.Z
# Wait for Rehearse Stable to succeed, including the seal job.
python -I tools/package.py preflight
if ($LASTEXITCODE -ne 0) { throw 'Do not tag: rehearsal is not eligible' }
git tag vX.Y.Z HEAD
git push origin refs/tags/vX.Y.Z
```

Preflight and promotion check the same repository, workflow, branch, commit, successful run attempt, current Stable baseline, public key, macOS signing mode and immutable artifact IDs and digests. Artifacts last seven days. If anything expires or changes, rerun the entire rehearsal at that commit and repeat preflight. The tag job verifies each downloaded archive before extraction. If a tag already exists, retry the failed release jobs without moving it.

Use the actual workspace version and normally create a new tag. Deleting a version tag requires explicit user authorization naming that tag. Permission to publish or retry a release is not permission to delete a tag. Before deletion, verify the remote target and publication status. For an unpublished Stable build, rehearse the corrected commit first, then delete the authorized tag only if its target is unchanged and recreate it on the verified commit. Never force-update a tag or replace published binaries under the same version. Downloaded executables still require the appropriate native runtime and setup described above.

### Stable package channels

The package managers use the same [stable downloads](https://github.com/gloridifice/e-agent/releases/latest) as manual installations. No additional build or server package is needed. Use one terminal package manager per machine; close both clients and stop the service before upgrading. Keep separately installed clients on the same release.

| Channel | Installation | Contents |
| --- | --- | --- |
| [Scoop bucket](https://github.com/gloridifice/scoop-bucket) | `scoop bucket add gloridifice https://github.com/gloridifice/scoop-bucket` then `scoop install gloridifice/e-agent-tui` | Windows x64 terminal pair |
| [Homebrew tap](https://github.com/gloridifice/homebrew-tap) | `brew tap gloridifice/tap` then `brew install gloridifice/tap/e-agent-tui` | Apple Silicon macOS 14+ or Linux x86-64 (glibc) terminal pair |
| Homebrew Cask | `brew install --cask gloridifice/tap/e-agent` | Apple Silicon macOS 14+ app including both commands, without linking them onto `PATH` |
| [mise GitHub backend](https://mise.jdx.dev/dev-tools/backends/github.html) | `mise use -g 'github:gloridifice/e-agent[matching=TUIONLY_]@0.5.0'` | Terminal pair on the three supported targets. Substitute the desired stable version without `v`; automatic version discovery can lag. |
| [WinGet submission](https://github.com/microsoft/winget-pkgs/pull/519371) | After acceptance and indexing: `winget install --id Gloridifice.EAgent -e` | Windows x64 per-user Setup with the existing updater and optional `PATH` integration |

The bucket and tap each run **Refresh stable packages** every six hours using only their own repository token. Verify the new versions before announcing availability. To retry or refresh immediately, run `gh workflow run refresh.yml -R gloridifice/scoop-bucket` or `gh workflow run refresh.yml -R gloridifice/homebrew-tap`. Check that schedules remain enabled after long periods of repository inactivity. The job checks GitHub asset digests against `SHA256SUMS`, refuses downgrades and changed digests at the same version, and commits only changed manifests. Run `install.yml` in either repository to exercise a clean installation and removal.

The [channel scripts](../../tools/distribution/channels/) are deployed as reviewed snapshots, not fetched and executed at refresh time. When changing them, copy `stable.py` to `.github/stable.py`, `scoop.py` or `homebrew.py` to `.github/update.py`, and `refresh.yml` to `.github/workflows/refresh.yml` in the corresponding checkout. Run `python -B .github/update.py` from its root, review the diff and push it to `main`.

[Package channels](../../.github/workflows/package-channels.yml) runs independently after a successful stable release or manually for the current Latest tag. It tests mise and uploads validated WinGet manifests. To submit automatically, configure `WINGET_TOKEN` for the publisher fork and upstream PR creation only. Without it, run `python tools/distribution/channels/winget.py --tag v0.5.0` on Windows with WinGet and `gh` signed in, substituting the current tag. Inspect `target/winget/` and check for other submissions, then repeat with `--submit` to open a PR from `gloridifice/winget-pkgs`. Only the contributor can accept a requested CLA. Upstream validation and indexing are separate from GitHub publication.

### Development changelog

Generate development changelogs locally with [`cliff.toml`](../../cliff.toml), the same configuration used for release notes. Changes are grouped by Conventional Commit type, with scopes, commit links, and breaking-change markers. Non-conventional messages are retained under `Other`; ordinary merge commits and release-version commits are omitted. Generation uses local Git history and release tags reachable from the checked-out commit, without remote API enrichment or external command execution.

Install the git-cliff version pinned in the release workflow and run from a checkout with complete history and tags:

```powershell
git cliff --config cliff.toml --offline --no-exec --use-branch-tags
git cliff --config cliff.toml --offline --no-exec --use-branch-tags --unreleased
```

To preview a release's notes, check out that release tag and run:

```powershell
git cliff --config cliff.toml --offline --no-exec --use-branch-tags --current --strip header
```

## Integration diagnostics

Use the [isolated DSH compatibility checks](testing.md#dsh-compatibility-gate) for DSH startup and ACP diagnostics. Use the [performance methodology](performance.md) for session diagnostics, timed frame and syntax workloads, and Tracy.
