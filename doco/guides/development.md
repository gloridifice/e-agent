# Development

> Status: Current
> Authority: Repository development workflow. User-facing installation and update instructions remain in the root [README](../../README.md).

Windows and PowerShell are the primary development environment. Run commands from the repository root unless a command changes directory explicitly.

## Prerequisites

The DSH frontend requires Git, Rust/Cargo, Node.js/npm, pnpm, and DSH:

```powershell
npm install --global pnpm
npm install --global @deepseek-ai/dsh
```

The Pi frontend requires the official Pi runtime on `PATH`:

```powershell
npm install --global @earendil-works/pi-coding-agent
```

See [prompt queues](../specs/interaction-and-sessions.md#prompt-queues) for the controls currently exposed by the session service.

Initialize the pinned desktop dependency before resolving workspace packages, including in a new Git worktree:

```powershell
git submodule update --init --recursive
```

## Install with Cargo

`cargo install e-agent --locked` installs both `e` and `e-server` from crates.io. To install or upgrade both from a checkout, run `cargo dev` from the repository root. It is an alias for `cargo install --path crates/e-agent --locked`.

Before upgrading, close `e` and stop any running `e-server`. If `cargo install --list` shows `e-server` as a separately installed package, run `cargo uninstall e-server` first to avoid a binary name conflict.

See [DSH integration](dsh-integration.md) before changing or deploying the bridge.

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

`e cursor` selects the separately installed [Cursor Agent CLI](https://github.com/agentclientprotocol/registry/tree/main/cursor), not Cursor IDE or Grok Build. Use the native Cursor CLI to authenticate outside `e`. The first eligible send starts ACP. If Cursor requires workspace trust, check the exact directory before choosing **Trust and send**. Cursor remembers trust and may extend it to subdirectories. Press Enter or Esc to cancel without sending. Without `cursor-agent` on `PATH`, use `--executable` or `EAGENT_CURSOR_EXECUTABLE` with an absolute path. On Windows, point to `cursor-agent.cmd` in the official package or installation, and keep the shipped runtime next to its package entry point. Cursor is not bundled. An already-running service may need restarting to pick up environment changes. See [Cursor native bindings](../specs/runtime-and-adapters.md#cursor-native-binding) for model and control limits.

Use `e history list` to find application history IDs, `e history read <id>` to read captured records, `e history index <id>` to publish a bounded local index with readable records, and `e history pending <id>` to inspect unresolved delivery metadata. `e history guidance <id>` prints optional reference instructions for manual use with an agent that already has access to the index and its parts. Supply the same `--state-dir <absolute path>` prefix used when starting the application, if any. These commands do not read a native session, change permissions, or submit model work.

In the TUI, use `/resume` to search recent e conversations in the current workspace and its Git worktrees, and subscribe to the selected conversation. From the shell, use `e resume` to list recent conversations and `e resume <e-id>` (also `--resume` or `-r`) to reopen one in its saved workspace. This restores only application data; a native session ID or file is not accepted. New and reopened panes do not start a backend until an eligible send. Use `e --help` for launch options and application maintenance commands.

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

Run `python3 tools/package.py` to build both speech helpers, the CLI pair and Desktop. Add `--variant preview` for an optimized Preview DMG with the device entry or `--variant debug` for Debug. The local macOS compatibility command `python3 tools/macos/package.py` accepts `--preview` or `--debug`, never both; these overrides are unavailable to publication jobs. `--helpers-dir DIR` can reuse trusted arm64 helpers locally. The packager signs helpers before embedding their digests and verifies the extracted CLI and mounted DMG. Find the CLI tarball, app and DMG under `target/packages/macos-arm64/<variant>/`. Install the whole app for microphone access, or extract both CLI binaries together. Local and manual **macOS packages** builds use ad hoc signatures, not notarization.

## Windows speech engines

Use the Windows package below to test local dictation. Packaging [builds both CPU helpers](../../tools/distribution/voice.py) and pins their SHA-256 digests in Desktop. Keep the two `e-voice-*.exe` files alongside that client. No separate engine release or signing step is needed. A plain Cargo build does not bundle helpers; cloud transcription remains available. Models are downloaded on demand in Voice settings.

## Native desktop (Windows)

For UI changes, follow the [desktop style guide](desktop-style.md) and check the result with the fixtures below. Run `cargo run --locked -p e-desktop --example components` to explore the [native gallery](../../crates/e-desktop/examples/components.rs). It uses the application's controls and bundled presets without starting the service or saving settings. Open **Control states** to exercise step limits, disabled switches and a draft-dependent action. Try the bundled presets, 75–200% zoom, both languages and reduced motion, then check the same controls in the desktop mock for focus and layout interactions.

Declare new GPUI icons in [`define_icons!`](../../crates/e-desktop/src/icons.rs) and use `Glyph::Name` instead of `IconName::Name` so the desktop binary embeds the SVG.

On Windows, run binaries directly from Cargo's output directory for an [isolated development environment](../specs/configuration-and-storage.md#windows-environment-selection). This applies to `cargo run` and `target/release` as well as `target/debug`. Despite its name, `cargo dev` installs into Cargo's bin directory and uses production data. Copying executables out of a Cargo profile directory also loses development detection.

Build the client and a compatible sibling service from the same checkout. The default executable remains the terminal client. Desktop is not part of `cargo install e-agent` or the two-binary release archive.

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

### LAN workspaces

Use matching live Debug or Preview Desktop and `e-server` builds on two devices running Windows or Apple Silicon macOS. With the default macOS identity store, run in a signed-in desktop session with the default Keychain unlocked. Only `e-server` requests Keychain access for LAN identity, including when visiting. An ad hoc rebuild or service restart may prompt again. Verify the requesting program before granting access. A locked SSH session cannot substitute for that approval. Use separate test state directories and disposable projects. The globe beside Projects opens device management. On the execution host, open **Share this PC**. Review **Shared projects**, check the suggested private IPv4 address and choose a free UDP port before turning on **Allow LAN connections**. If the host has multiple interfaces, enter the address on the intended network. Shared agents can execute commands with the host user's permissions. Only share with devices you trust.

Generate a one-time code or set a custom password under **Share this PC** and share it privately with the visitor. On the visiting desktop, open **Connect**, select a discovered host or enter its address manually, then enter the secret and choose temporary or remembered access. On the host, review the requesting device, requested persistence and execution risk before deciding. On the visitor, expand the admitted host under **Devices** to add a project. Use device details to inspect fingerprints when needed. See [remote workspaces](../specs/interaction-and-sessions.md#remote-workspaces) for control and disconnect behavior.

**Optional macOS file storage.** This stores the LAN private key **unencrypted**. Any process running as you, and anyone with access to an unprotected backup, may be able to impersonate your device. Keep Keychain protection unless you accept that risk. Quit all clients using this state directory and wait for `e-server` to exit. Use the matching server binary and the exact absolute [state directory](../specs/configuration-and-storage.md#macos-environment-selection). Choose **one** command:

```sh
# Existing Keychain identity: approve one read and keep the same fingerprint.
e-server --state-dir "$STATE" --lan-file-import --accept-plaintext
# New root only: create a file identity without accessing Keychain.
e-server --state-dir "$STATE" --lan-file-create --accept-plaintext
```

Import leaves the original Keychain item and reference intact. Compare the printed public fingerprint with the prior device details before reconnecting. The [selection persists](../specs/configuration-and-storage.md#execution-host-bookmarks) across service restarts. A running service holds the root lock. On denial, missing files or verification failure, stop and check the selected root and storage; do not delete identity files, create a replacement or switch to an older build. This command does not migrate agent or dictation credentials.

Discovery uses UDP broadcast on port 47621. If broadcasts are blocked, use the explicit host address and port. Check the firewall rule for the chosen private network and UDP port. Do not expose the listener to the Internet. Neither hidden fixtures nor loopback verify two-device discovery, routing or firewall behavior.

### Hidden Windows fixtures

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

`e-desktop --build-info` emits one JSON object (`version`, `variant`, `capabilities`, `channel`, `previewTag`) on stdout and exits without loading application state. On Windows, capture stdout, for example with `.\app\e-desktop.exe --build-info | ConvertFrom-Json`. Debug assertions identify Debug; optimized builds are Release unless built with the opt-in `e-desktop/preview` feature. Preview currently aggregates `device-entry`. Add new experiments as independent Desktop features, gate their own UI at compile time, enroll them in the `preview` aggregate and include them in the build identity and Preview package validation. To promote an experiment, make its intended surface available in Release and remove the experimental capability from the aggregate, identity and validation together. A direct capability opt-in is still reported and is not accepted as a public Release.

The speech build caches the verified Sherpa archive and Cargo outputs in `%TEMP%/ev-desktop`; set `E_VOICE_TARGET_DIR` to choose another short path for MSBuild. Local builds always report `channel: disabled`. Only publication jobs select `stable` or `preview`; `previewTag` is null except for published Preview. The packager checks the final client after component reuse against its `builtVersion`, which can differ from the release version. No client checks for updates yet.

## Static desktop demo

Use Node.js 22.12+ and npm from a repository checkout. The [homepage](../../website/src/main.tsx) and [interactive replica](../../website/replica/src/DesktopReplica.tsx) share one Vite project. You do not need Cargo, the GPUI submodule, a running agent or `e-server` to work on the site.

From the repository root, install the locked dependencies and start the development server:

```sh
cd website
npm ci
npm run dev
```

Open the local URL Vite prints. Changes to the React components and CSS appear without a manual rebuild. Stop the server with Ctrl+C. Run `npm ci` again after switching to a different lockfile.

To check the production build, stay in `website/` and run:

```sh
npm run build
npm run preview
```

The build type-checks the site and writes static files to `website/dist/`. Preview serves the last build, not the source tree. Rebuild after edits. Deploy the **contents** of `dist/` together, including `assets/` and `licenses/`, over HTTP(S). Asset URLs are relative, so a subdirectory works. Opening `index.html` directly from disk is not supported. Commit [package.json](../../website/package.json) and its lockfile together, not `node_modules/` or `dist/`.

Verify the Tide cover and playback controls at wide and narrow sizes. Scroll down to the demo and again to product details, then reverse the sequence. The cover’s plus button opens details directly. Check that each entry shows the matching measurement or example and that Install opens GitHub Releases. Scrolling inside a conversation or preview should not change scenes until a new gesture at its boundary. Re-enter the demo to check that drafts survive. The site supports Simplified Chinese, English, Japanese and French. The replica uses Chinese for a Chinese site and English otherwise. Its gear menu offers those two languages and updates the site preference. Check that switching languages updates the sample conversations without resetting drafts or changing user messages. The gear menu also switches the workspace theme and toggles masking for sensitive previews. Open **Parallel agent checks** to try the nested worktree rows and the masked example. Click the blocks to reveal the sample, then select another tool and return to check that the mask is back. Reloading resets the simulated workspace but preserves explicit display preferences when browser storage is available.

The build reads the [Chinese](../../crates/e-desktop/src/demo.json) and [English](../../tools/record-desktop/demo.en.json) samples and desktop assets directly from the checkout. Keep session IDs, task IDs and item order aligned across both files so selections survive language changes. Both files ship to visitors; keep their contents public-safe. See [static demo boundaries](../architecture.md#static-desktop-demo).

## Pi workflows

Sign in and out using the native agent CLI (for Pi, run `pi` and use its `/login` or `/logout`). `e` uses the native agent's credentials without managing them. Reopening an e conversation is not a native fork or clone. See [interactive availability](../specs/interaction-and-sessions.md#interactive-availability) for the controls not exposed by the service.

## Dependencies

Cargo uses the official crates.io registry. Add dependencies to the owning package manifest:

- Native backends and session service: `crates/e-server/Cargo.toml`
- Application composition, effects, and executable targets: `crates/e-agent/Cargo.toml`
- Headless contracts and worker infrastructure: `crates/e-runtime/Cargo.toml`
- Execution host selection and headless client: `crates/e-client/Cargo.toml`
- Shared highlighting and key bindings: `crates/e-frontend/Cargo.toml`
- Terminal state or rendering: `crates/e-tui/Cargo.toml`
- Native desktop, including the `vendor/yummy-gpui` path dependency: `crates/e-desktop/Cargo.toml`

Commit the root workspace `Cargo.lock`. The legacy vendoring script (`tools/vendor-crates.mjs`) is retired; do not depend on it.

## Release

All Rust packages inherit one workspace version. Only publishable crates are released together with [`cargo-release`](https://github.com/crate-ci/cargo-release). Install the release tool once:

```powershell
cargo install cargo-release --locked
```

Before publishing, start from a clean `master` checkout and run the package verifier described in [testing](testing.md). To publish the version already declared in the workspace:

```powershell
cargo release --workspace             # dry run
cargo release --workspace --execute   # publish, commit, tag, and push
```

For later releases, select the increment explicitly; all package versions, the internal version requirements, and `Cargo.lock` are updated together:

```powershell
cargo release patch --workspace
cargo release patch --workspace --execute
```

Cargo-release publishes the independent libraries `e-runtime` and `e-frontend` before their dependents `e-tui` and `e-server`, then `e-agent`, using one shared `v<version>` tag. The pre-release hook clears cached local-registry sources for each selected package's current version and cleans that package's build artifacts when such sources exist. This prevents repeated dry runs from reusing an older same-version archive; downloaded crates.io sources are left intact, and normal publish verification stays enabled.

Never use `--allow-dirty` or `--no-verify` for an executed release. Uncommitted changes also make the dry run fail, even if all package builds pass. A crates.io version cannot be overwritten; yank a bad version and publish a new synchronized patch instead.

### GitHub binary releases

Pushing a stable `vX.Y.Z` tag triggers [the release workflow](../../.github/workflows/release.yml). The tag must match every Rust workspace package version; prerelease tags are not accepted. The workflow checks generated bridge assets and protocol artifacts, runs bridge tests, then builds `e` and `e-server` for Windows x64 (MSVC) and Linux x64 (GNU, built on Ubuntu 22.04).

Each CLI archive contains both executables, the `e` README, the project license files, and the license notices for the embedded KaTeX fonts and gpu-lexer model. The [Windows package workflow](../../.github/workflows/windows-desktop.yml) checks out the public pinned GPUI submodule and builds Desktop separately. Its installer and portable ZIP include both clients, the speech helpers, the service and app-local Visual C++ runtime. A client update ZIP includes the speech helpers but excludes the service and shared runtime; the full update ZIP includes all of them. These archives provide distribution inputs, not an installed update engine.

Use **Actions → Windows desktop packages → Run workflow** to rehearse builds without publishing. The manual artifact uses revisions 1/1 and an ephemeral Ed25519 test key. It includes the test public key, signed manifest and checksums. Do not trust this key in production. The workflow tests portable storage, Setup, reinstallation, PATH ownership and uninstall on a disposable hosted runner.

To publish a Preview, first make [Publish Preview](../../.github/workflows/preview.yml) available on the repository default branch. Protect `dev/main` and restrict the `preview-signing` environment to it. Generate a separate Ed25519 pair as below: use repository variable `PREVIEW_UPDATE_PUBLIC_KEY` and environment secret `PREVIEW_UPDATE_PRIVATE_KEY` in `preview-signing`. Run **Actions → Publish Preview → Run workflow** on `dev/main`. The workflow chooses `preview-YYYYMMDD.N` (UTC, next daily tag), builds Windows x64 and Apple Silicon at the same commit, and publishes a GitHub prerelease without moving Latest or changing Cargo versions. The signed manifests are `preview.json` and `preview-macos-arm64.json`; stable uses `latest.json` and `latest-macos-arm64.json`. Each has a detached `.sig`. The metadata authenticates the listed downloads; it is not an operating-system publisher certificate.

Both channels publish unsigned Windows binaries and ad hoc signed macOS packages by default. SmartScreen or Gatekeeper may warn or block first launch. Check the source and `SHA256SUMS` before installation. No Authenticode signing is configured. To require Apple notarization, protect the release tags and the `macos-signing` environment (including `dev/main` for Preview), then set repository variables `MACOS_SIGNING_MODE=developer-id` and `MACOS_IDENTITY` (the exact Developer ID Application certificate name including Team ID). Configure environment secrets `MACOS_P12_BASE64`, `MACOS_P12_PASSWORD`, `MACOS_API_KEY_BASE64` (the `.p8` key), `MACOS_API_KEY_ID` and `MACOS_API_ISSUER`. The [macOS workflow](../../.github/workflows/macos.yml) separates helper signing and final signing from compilation and smoke tests. Both signing jobs may require approval. In this mode publication requires notarization, stapling and Gatekeeper checks. Missing credentials fail the release, not a fallback to ad hoc. The legacy `MACOS_RELEASE_ENABLED=true` still selects Developer ID if no mode is set. Use `adhoc` explicitly to switch back.

Run `python -m pip install -r tools/distribution/requirements.txt` and `python -m unittest discover -s tools/distribution -t tools` for release checks. Local packaging does not need the signing library.

Before the first stable desktop tag:

1. Protect stable tags and the `release-signing` GitHub environment with reviewer approval. Generate an Ed25519 key pair offline. Set repository variable `UPDATE_PUBLIC_KEY` to base64 SPKI DER and environment secret `UPDATE_PRIVATE_KEY` to base64 PKCS#8 DER (single lines, not PEM). Keep the private key out of source, logs and build jobs. The signing step checks the key pair. Coordinate the public key with the client trust anchor before distributing an updater.
2. Set repository variable `UPDATE_BOOTSTRAP_TAG` to the exact first stable desktop tag, for example `v2.2.0`, only when the previous stable release predates signed manifests. Remove it after publication. Missing or invalid prior metadata otherwise stops the release. Publish one stable tag at a time.
3. Review the signed release inputs before approving the signing environment. The stable job compares each component's build inputs against the last stable signed `latest.json`. It preserves the revision and verified prior bytes of unchanged components. The client includes both `e` and `e-desktop`; both link the server library, so shared library edits can advance both revisions. The shared runtime DLL belongs to the service for replacement purposes. The package version identifies the release; `builtVersion` identifies the original component build.

The publish job alone gets repository write permission. It verifies the signature and package digests, generates release notes and `SHA256SUMS`, uploads a draft, downloads and checks its contents, then publishes. On failure inspect the draft; do not make an unverified draft public. Rerun the publication job with the same signed artifacts after removing a failed draft.

The existing cargo-release flow pushes the shared tag and therefore triggers binary publication automatically. To publish binaries without publishing to crates.io, commit synchronized package versions and `Cargo.lock`, then push the corresponding tag manually:

```powershell
git tag v0.1.0
git push origin v0.1.0
```

Use the actual workspace version and a new tag; do not move an existing release tag. The GitHub workflow does not publish crates to crates.io. Downloaded executables still require the appropriate native runtime and setup described above.

### Development changelog

GitHub Actions only runs the tag-triggered release workflow. Generate development changelogs locally with [`cliff.toml`](../../cliff.toml), the same configuration used for release notes. Changes are grouped by Conventional Commit type, with scopes, commit links, and breaking-change markers. Non-conventional messages are retained under `Other`; ordinary merge commits and release-version commits are omitted. Generation uses local Git history and release tags reachable from the checked-out commit, without remote API enrichment or external command execution.

Install the git-cliff version pinned in the release workflow and run from a checkout with complete history and tags:

```powershell
git cliff --config cliff.toml --offline --no-exec --use-branch-tags
git cliff --config cliff.toml --offline --no-exec --use-branch-tags --unreleased
```

To preview a release's notes, check out that release tag and run:

```powershell
git cliff --config cliff.toml --offline --no-exec --use-branch-tags --current --strip header
```

## Bridge development

Bridge source changes are not visible to a running DSH service until the deployed package is replaced and DSH is restarted. Before a packaged build, run `node tools/sync-release-assets.mjs` so the DSH module in `e-server` embeds the current generated mirror. Follow [DSH integration](dsh-integration.md) for packaged and development deployment flows, and [testing](testing.md) for bridge and compatibility checks.

## Integration diagnostics

```powershell
node tools/probe-online.mjs       # check whether the bridge is online
node tools/hello-test.mjs         # send hello and print startup frames
cargo run --example smoke_snapshot -- tools/cache/snapshot-sample.json
```

Startup probes, snapshot capture, frame workloads, syntax workloads, Tracy, and timing environment variables are maintained in the [performance measurement methodology](performance.md). Keep this guide focused on procedures; preserve only decision-relevant current measurement evidence in the owning Doco document, not in a separate history tree.
