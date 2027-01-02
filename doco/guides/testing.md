# Testing and validation

> Status: Current
> Authority: Repository validation policy and compatibility gates.

Choose checks according to the risk and scope of the change. Run existing checks where relevant. Add or update tests to protect behavior or architecture that can realistically regress, not merely to increase coverage.

## Rust

Prefer the narrowest relevant test command, for example:

```powershell
cargo test --lib <module>
cargo test <test_name>
```

Do not run the full `cargo test --lib` or `cargo test` suite unless the user requests it or the change genuinely requires workspace-wide validation. Small changes may require no tests.

For small and medium Rust tasks, do not run workspace formatting or Clippy merely as an end-of-task ritual. For large or cross-cutting Rust changes, run:

```powershell
cargo fmt --all
cargo clippy --all-targets
```

Before committing Rust changes, `cargo fmt --all --check` must pass.

When changing `e-server` production module dependencies, run `cargo test --locked -p e-server --test architecture` before committing.

Tests must not depend on external configuration or theme files. Do not add tests for theme styling.

### Public update mirror

For a Windows distribution smoke check, set `UPDATE_PUBLIC_KEY` to the trusted Stable public key used by publication and run `cargo test --locked -p e-desktop public_mirror_serves_the_publishers_signed_client -- --ignored`. This requests both public copies of the latest mirrored Stable manifest, verifies their identity and signature, then downloads and checks the client archive in a temporary file. It does not install or launch the package.

## Client composition

Run [the composition check](../../tools/acceptance/client-composition.mjs) separately for each production target. A workspace build can unify Cargo features that an isolated app must not enable. The check follows normal dependency edges, rejects local IPC and sharing features on mobile and rejects the direct visitor on Desktop. It then builds the selected package unless `--graph-only` is supplied.

```sh
node tools/acceptance/client-composition.mjs desktop --features preview
node tools/acceptance/client-composition.mjs desktop --target x86_64-pc-windows-msvc --graph-only
node tools/acceptance/client-composition.mjs native-ui
node tools/acceptance/client-composition.mjs terminal
node tools/acceptance/client-composition.mjs tui
node tools/acceptance/client-composition.mjs mobile --package e-client --no-default-features --features direct
node tools/acceptance/client-composition.mjs mobile --package e-mobile --graph-only
```

Check the visitor library and app separately. Use the [iOS packaging tool](mobile-ios.md) for the application identifier and [loopback acceptance](ios-acceptance.md) for pairing, platform identity storage and session recovery. A passing graph does not verify runtime behavior.

## Linux x64 checks

Use the [development build](development.md#linux-x64-development) in a disposable desktop account. Run each native session separately: on Wayland check `WAYLAND_DISPLAY` and launch with `DISPLAY` unset; in an X11 session check `DISPLAY` and unset `WAYLAND_DISPLAY` and `WAYLAND_SOCKET`. XWayland alone does not qualify an X11 desktop. A Cargo graph or cross-check does not test linking, presentation, input or the driver.

Run service fixtures in a private shell with `umask 077`. Ubuntu user services can inherit `0002`, which makes some temporary parents group-writable. IPC correctly refuses those roots; do not relax the ancestor checks.

```sh
node tools/acceptance/client-composition.mjs desktop --target x86_64-unknown-linux-gnu --features preview --graph-only
cargo test --locked -p e-runtime --lib launcher_and_shebang_use_only_absolute_search_directories
cargo test --locked -p e-runtime --features lan --lib lan::unix::tests
cargo test --locked -p e-client --features local-catalog --lib bot_edits_refresh_the_catalog_without_a_worker
cargo test --locked -p e-agent --features lan --test lan_service
cargo test --locked -p e-desktop --bin e-desktop bundled_helper_rejects_missing_or_replaced_executable
cargo test --locked -p e-desktop --bin e-desktop pty::
```

The [loopback checks](#loopback-visitor-recovery-on-macos-and-linux) need an executable local temporary filesystem and `/usr/bin/python3`. Separately check a real session with a consenting second device. Check that Release has no device entry and its service does not accept LAN operations.

On each display server, test move, double-click, edges, scale, minimize, restore and close. Use a Chinese IME in the composer, search field and terminal. Commit, cancel and choose candidates with Space, Enter and Escape; verify no premature submit, interruption or microphone start. Paste mixed-language text, PNGs and long text, drop files with spaces and Chinese names, pick files via the portal, inspect Preview and verify terminal cwd, interrupt and exit. Copy from the CLI and paste into another application while the CLI is still open, including X11 without a clipboard manager. Exercise the existing agent, Bot and dictation workflows separately from fixtures; never use personal credentials, a live clipboard or microphone without consent.

### Linux package checks

Build both [local variants](development.md#linux-x64-packages) on x86_64 GNU/Linux. The packager checks the extracted AppImage, DEB, RPM and standalone CLI without installing them. It reads back the DEB and RPM name, version-release and architecture and rejects changed payload bytes, modes or links, missing runtime libraries, stale speech pins and failed launches. Run the distribution tests with both `dpkg` and `rpm` available to exercise their native version comparators. For the next build compare `dpkg-deb -f FILE.deb Package Version` and `rpm -qp --queryformat '%{NAME} %{VERSION}-%{RELEASE}' FILE.rpm` to the [package identity](../specs/configuration-and-storage.md#linux-distribution-and-update-metadata) derived from `e-desktop --build-info`, not just to the download filenames. With Docker available, run the same dependency, command, removal and data-preservation checks as CI in disposable Ubuntu and Fedora containers:

```sh
python3 -m unittest discover -s tools/distribution -t tools
for variant in release preview; do
    sh tools/linux/check-install.sh "target/packages/linux-x64/$variant/dist"
done
```

Use a separate desktop account for mounted AppImage and installed-package acceptance. Check the real launcher name, icon and grouping on both display systems. In a path containing spaces launch Desktop, use the matching CLI with the same disposable state root, close the initiating client and check service continuity, sibling access, dictation with both helpers and orderly shutdown. Compare executable hashes across the three installed trees. Test reinstall/upgrade, conflicting channel ownership, removal of the entry, icon and commands, and retention of private data. Repeat with the FUSE-free extracted tree. Container checks do not cover these desktop and mount lifetimes.

For publication tests use only disposable channel keys and a local artifact directory. Require the matching `--build-info` fingerprint, exact Linux manifest tag and signature, and rejection of a modified download or mixed signature. Never run `publish` for a rehearsal. A local disabled-channel build is not evidence of application update acceptance.

## Loopback visitor recovery on macOS and Linux

Use the isolated deterministic Pi peer, not a configured account. The ignored tests include the real continuation timeout. Run from the repository root:

```sh
cargo test --locked -p e-client --features lan,direct --lib fleet::tests -- --include-ignored --test-threads=2
cargo test --locked -p e-desktop --features e-server/lan --bin e-desktop live_proxy_unknown_delivery_recovers_without_resending -- --ignored --nocapture
```

The relay drops replies but leaves the outbound submission intact. Both visitors must reconcile the original host queue without resending. The Desktop test uses GPUI test input and real service connections to check the warning, draft and recovered controls. It does not qualify a native window or a second physical machine.

## Desktop agent acceptance

The [supervisor skill](../../.agents/skills/desktop-agent-acceptance/SKILL.md) drives the [runner](../../tools/desktop-accept.mjs) in a Windows interactive DirectX session. Use Node.js 24, FFmpeg with `drawtext`, Windows Arial, and the [native build prerequisites](development.md#native-desktop-windows). The build stages matching debug-only binaries under the Cargo target directory. It does not install a CLI or log in. Rebuild after changing Rust or the GPUI submodule.

```powershell
$runner = 'tools/desktop-accept.mjs'
node $runner build
node $runner doctor
node $runner plan --mode fixture --out target/visual
node $runner run --plan target/visual/plan.json
node $runner plan --mode offline --suite full --out target/local
node $runner run --plan target/local/plan.json
```

`fixture` replays Preview privacy and sidebar tasks without a service. `offline` uses the actual local Desktop, service and installed Pi, Codex, DSH and OMP CLIs with disposable profiles and loopback model endpoints. Use trusted executables; directory isolation is not a sandbox. Offline cases exercise both directions of handoff, separate chats, interruption and queueing. Pi supplies the deterministic file and shell tools, history, delegation, independent launch and command cases. Full also checks queued handoffs, alias resolution, failed reads, refusal of unplanned launches, a deliberately unavailable handoff target, paused wake-ups and late child results. A disposable Pi fixture exits during a pending write review to check withdrawal without approval or replay. DSH covers an exact `deepseek-official/deepseek-v4-flash` selection with low effort, chat and reopen, directed handoffs, interruption, queueing, a native read and a denied shell review, and managed delegation. `history-dsh` exercises model-facing search/read. Select `spawn-dsh-pi` or `spawn-dsh-codex` explicitly for an independent launch; DSH is not itself an independent session target. These cases do not establish hosted behavior.

### Callback batch rendering

Build matching applications and service (`cargo build --locked -p e-agent -p e-desktop --bin e --bin e-server --bin e-desktop`). With the installed Pi CLI and Bash available, run each mode from an interactive terminal:

```powershell
node tools/acceptance/callback-batches.mjs desktop
node tools/acceptance/callback-batches.mjs tui
```

The runner uses disposable application and Pi profiles and a loopback model, not hosted inference. Select `acceptance/baseline` and send `QA_CALLBACK_BATCHES`. Compare the 16-row and 4-row groups against `groups.jsonl`; scroll up if needed. On Desktop check a row's **Open log** action. Wait for one silent notice after the second group. Send `QA_CALLBACK_VISIBLE` in the same conversation; the previous notice stays, but the new turn has no notice after `QA_VISIBLE_CALLBACK_REPLY`. Capture live evidence, close normally, then reopen without sending (Desktop: select the saved chat from the sidebar). Compare order, intra- versus inter-batch spacing, notices and log affordance on replay. The runner prints its evidence directory. For Chinese, pass `target/debug zh-CN` after the mode and use the Desktop language picker if Desktop is still in English. Loopback request logs do not establish rendered acceptance.

### Thinking compatibility

For [A11 and A12](../specs/agent-admission.md#required-outcomes), record the CLI version, route and observed mode: streamed text, streamed summary, completed block or progress only. Model effort controls and a field named `thinking` alone are not proof of display permission. Establish which fields the native interface publishes to the user. Do not treat missing evidence as proof that a feature is unavailable.

Use distinct synthetic markers for displayable content, private data and the answer. Exercise split chunks, a completion-only response, tool activity, cancellation and a subsequent turn. Inspect Thinking in the TUI and select it in Desktop Preview. Check order, exact text, no duplicated final, no stale animation, and isolation from the answer and subsequent model input. Negative cases must keep private markers and signatures out of frontend events, stored records and diagnostics. Report protocol fixtures separately from native CLI and rendered evidence.

### Model compatibility

After `build` and `doctor`, run this before qualifying an adapter or CLI update. Use a fresh output directory outside the project under test and trusted CLI installations. The command uses the selected registration profile (`EAGENT_CONFIG_DIR` when set). It never enables a disabled agent. Unlike `discover`, it **starts native workers** in temporary workspaces with existing native profiles. This can contact providers and create native session metadata. It sends no conversation input, grants no trust or permissions, and never retries a rejected selection as default. Cursor can refuse fresh temporary directories. For that agent only, `--cursor-workspace DIR` selects an existing, already trusted workspace for both idle checks. Use a non-sensitive directory; the runner never adds trust.

```powershell
node $runner compatibility --out $out
# For targeted regression checks, use another fresh output directory:
node $runner compatibility --out $next --reference reference.json
```

`inventory.json` records detached discovery and the routes and efforts published by the Desktop catalog after a disposable storage round trip. `compatibility.json` records build, revision, CLI versions, initial session identity, directory differences, requested samples and confirmations. Check every enabled agent. Matching display names do not establish identity. By default the runner samples a different model with an effort when available. Each sample starts a fresh worker and requires a matching ready-session result. When the initial native route is selectable and differs from the sample, the runner also switches back in the same idle session and checks the correlated acknowledgment. A null `switchTo` means no in-place switch was tested. Neither check simulates a rendered click.

For DSH, compare configured models before startup and the complete mounted directory after attachment. `liveOnly` lists providers that appear only once plugins load. Every mounted route must reach the Desktop catalog; a missing model from a configured provider fails the check. ACP reports effort options only for the current DSH model. `effortsChecked` identifies the initial and sampled models whose options were actually compared; it does not qualify other effort lists.

A reference is keyed by agent. `samples` selects one to eight initial routes per agent. Optional `models` is the **complete** independent native directory normalized to selectable provider/model IDs and effort lists, not a copy of the Desktop inventory. Include `version` to pin that observation. A single entry needs independent confirmation because the same parser could truncate both directories. Use native evidence from the same account and CLI, not labels, speculative aliases or credentials. Example sample request (replace IDs with the native mapping under test):

```json
{"cursor":{"samples":[{"provider":"cursor","model":"MODEL_ID","reasoning_effort":"none"}]}}
```

`PASS` requires matching directories and sample confirmation. `FAIL` indicates a discovery failure, missing/extra/ambiguous route, effort mismatch or contradictory confirmation. `BLOCKED` means prerequisites or proof are missing, including a missing CLI, trust prompt or unavailable session catalog. `SKIPPED` identifies disabled agents. Any failure, blocker or all-skipped run exits nonzero. Do not treat a blocked agent, an omitted live route or an offline default as proof for an exact model. Investigate unavailable versions and changed profile data before recording a verdict.

The compatibility report leaves inference `SKIPPED`. For a real response and rendered picker check, obtain approval for a low-cost live `chat-<agent>` case below. Use a directed `handoff` for a switch and review the confirmed route and screenshot tiles. A metadata pass does not qualify a hosted send.

### Selecting live routes

Run `node $runner discover --out target/live` before authoring a live plan. Read `inventory.json` for installation, registration and fresh model candidates from the current native environment. Use an absolute `EAGENT_CONFIG_DIR` for a specific registration profile. Discovery sends no conversation prompts. It does not determine price, guarantee access or refresh the user's application catalog. Never select a stale application default because a probe failed.

The supervising agent writes `target/live/selection.json` with **local** IDs. Replace placeholders; omit unsupported effort. Each selected backend has one route for parent, child and independent work. Use `local-rate`, `subscription` or `user-approved` for the cost basis and a short non-sensitive reason. Unknown prices require explicit user approval. An omitted adapter is excluded, not passed.

```json
{
  "routes": {
    "pi": {"provider":"PROVIDER", "model":"MODEL", "effort":"low", "cost":"local-rate", "reason":"Lowest approved tool-capable rate"},
    "codex": {"provider":"PROVIDER", "model":"MODEL", "cost":"subscription", "reason":"Approved test quota"}
  },
  "allow": [],
  "limits": {"sends":4, "launches":0, "caseSeconds":120, "seconds":300}
}
```

```powershell
node $runner plan --mode live --inventory target/live/inventory.json --selection target/live/selection.json --only handoff-pi-codex,handoff-codex-pi --out target/live
# Only after approval of these routes, cases and limits:
node $runner run --plan target/live/plan.json --live APPROVED_DIGEST
```

`--only` accepts comma-separated exact case IDs or families. The default smoke plan selects a handoff ring; `--suite full` expands ordered pairs and return trips. Cross-chat switches are distinct from handoffs. The planner prints omitted cases and blockers. Use `allow` entries `child`, `session` and `command` only where expressly authorized. For Antigravity managed tools include `personalOAuth: true` on the route only for a qualified personal profile. Prefer an exact DSH model. A DSH native-default case instead requires `nativeDefault: true`, `cost: "user-approved"` and a reason; omit provider, model and effort for that case. Inventories expire after 24 hours; changing the runner, staged executables or plan also requires a new approval.

Live mode uses existing native authorization, not copied credentials. It can incur charges and create native history. Use a dedicated test environment with no sensitive project data. The plan limits application sends, managed launches and elapsed time, not native retries, tool loops or bills. A digest identifies a plan, not the identity of the approver. No automatic fallback to another model is allowed. Native trust, login and permission decisions require separate human attention; the runner never grants them. Resolve blockers outside the run and make a fresh plan.

### Reviewing evidence

Use `node $runner review RUN_DIRECTORY --failed` or omit `--failed` for all cases. The default evidence parent is the system temporary directory; `run --out DIR` selects another parent. Each run writes `summary.json`, `report.md`, `events.jsonl` and at most one numbered PNG sheet per case. Review the sheets per the skill and save independent verdicts to `review.json`. Machine pass alone does not certify visual quality. A blocked required case, timeout, missing evidence or failed check is not a pass. Treat screenshots as private: they can show local paths and model output. Do not share unreviewed artifacts.

## Desktop dictation correction

Use the [hidden Desktop fixture](development.md#hidden-windows-fixtures) for the composer and settings. To verify the actual direct adapter against DeepSeek, inject an authorized temporary key as `DEEPSEEK_API_KEY` into the test process environment without printing it. Then run:

```powershell
cargo test --locked -p e-desktop --bin e-desktop correction::tests::deepseek_live_synthetic -- --ignored --exact
```

This opt-in case sends only synthetic dialogue and dictation to the official API. It exercises the implemented adapter, not a separate HTTP client, and neither starts an agent nor reads the OS credential store. It checks contextual spelling, timing language and negation without printing the result. It does not test microphone permissions or capture.

## Release assets and package archives

Verify installation from the checkout into an empty temporary root, not the user's Cargo bin directory:

```powershell
$root = Join-Path ([System.IO.Path]::GetTempPath()) ('e-install-' + [guid]::NewGuid())
cargo install --locked --path crates/e-agent --root $root
& "$root/bin/e" --help
& "$root/bin/e-server" --help
```

Require successful exit from each command. Separately extract the candidate terminal archive into an empty directory and repeat both smoke checks against the extracted files. Verify Desktop with its matching sibling service and disposable state. A workspace build alone does not exercise distribution layout.

## Runtime qualification

Use [runtime-qualify.mjs](../../tools/runtime-qualify.mjs) to collect evidence for [Agent compatibility](../specs/agent-admission.md). Start from a clean checkout with the pinned submodule. Install the terminal driver using `npm ci --prefix tools` and prepare the local CLIs and Desktop prerequisites before running their respective suites. Keep the evidence parent outside the repository.

```powershell
$qa = 'tools/runtime-qualify.mjs'
$out = Join-Path ([System.IO.Path]::GetTempPath()) ('runtime-qa-' + [guid]::NewGuid())
node $qa list
node $qa offline --out $out
node $qa native --dsh-launcher $env:E_TEST_DSH_LAUNCHER --claude-executable $claudeExe --out $out
node $qa rendered --out $out
node $qa performance --out $out
```

Use absolute paths to trusted launchers. `--only` selects comma-separated case IDs, not entire contracts. `offline` checks the production dependency graph, deterministic peers and scrubbed replay. `native` exercises installed CLIs with local test endpoints. `rendered` records fixture or service-connected Desktop observations; follow the Desktop review workflow on **each printed evidence directory**. Compare the visible operand and Preview against the requested operation, not just a successful reply marker. Record a visual issue even when the machine check passed. Do not edit machine results.

Pass the generated run directories, not their common parent, to `node tools/runtime-qualify.mjs certify RUN_DIR [RUN_DIR ...]`. Use disjoint cases from the same clean revision, platform and architecture. Keep `run.json`, referenced logs and screenshots together. Inspect `matrix.json` for per-case observations and unresolved lanes. A scoped pass cannot certify a whole contract. Automated coverage is incomplete, notably for Cursor and Antigravity native loopback, full visual coverage and matched performance baselines. The certification command returns nonzero while mandatory evidence is missing. The deterministic CI check is not full certification.

To supply independent full-contract evidence, add `--review DIR` to `certify`. In that directory `admission-review.json` must identify the clean `revision`, `dirty: false`, `platform` and `arch` from the runs, a named `reviewer` and a `reviews` array. For each `(adapter, contract, layer)` in the matrix, record `status` (`pass` or `fail`), CLI or benchmark `version`, exact `route` including profile type, positive outcome (`observed`), failure-path outcome (`negative`), relative evidence `file` and its `sha256`. The reviewer must inspect that lane on the candidate, including any paths without a local driver. Do not infer coverage from a neighboring case. Omit unverified lanes. The tool checks the revision and file integrity, not reviewer identity or the truth of a review. A manual record cannot override failed or absent runnable checks or replace the per-tile Desktop review.

## DSH compatibility gate

The deterministic service test needs no installed DSH. To qualify a CLI upgrade on Windows, point `E_TEST_DSH_LAUNCHER` to the installed package's `lib/bin.js`. The native test uses an isolated DSH home and loopback Messages inference. It checks approvals, consecutive sends, descendant settlement, interruption and managed result ownership without using provider credentials.

```powershell
cargo test --locked -p e-server --test dsh_acp
cargo test --locked -p e-server --test dsh_acp -- --slow-start
cargo test --locked -p e-server --test dsh_acp -- --native
cargo test --locked -p e-server --test dsh_acp -- --native-parity
cargo test --locked -p e-server --test dsh_acp -- --native-models
```

`--slow-start` delays the first ACP initialization reply by 32 seconds and verifies that the original prompt reaches the worker and settles. This local regression exercises both the per-request and outer launch deadlines; it does not measure the installed CLI.

`--native-models` discovers a two-model ACP profile through an isolated, prompt-free session, selects exact models and separate efforts through the service, and verifies which route reaches the loopback Messages fixture. The deterministic service test also checks native-default restoration and that an unconfirmed effort does not reach a prompt. Neither check contacts a hosted inference service.

`--native-parity` uses a separate local-only scenario. It checks the inspect-only side prompt without parent tools, the fresh prompt after local compaction and actual DSH MCP search/read results against omitted history. It does not grant interactive permission.

The standalone ACP probe isolates native CLI behavior from the service. Install a candidate into a temporary prefix, then pass its launcher to the probe:

```powershell
$prefix = Join-Path ([System.IO.Path]::GetTempPath()) ('e-dsh-acp-' + [guid]::NewGuid())
npm install --prefix $prefix --ignore-scripts @deepseek-ai/dsh@0.2.2-rc.5
python tools/probe-dsh-acp.py (Join-Path $prefix 'node_modules/@deepseek-ai/dsh/lib/bin.js')
```

The probe creates a temporary DSH home and uses a loopback model fixture. It exercises consecutive prompts, output before the correlated response, overlap rejection, ordinary cancellation, completion and cancellation with native child work, and process loss without a terminal response. It does not validate access to a live model or app-managed MCP calls.

## Repeatable terminal acceptance

Run this from a Git checkout with Rust, Node.js 24 and npm. On Windows the reference native CLIs on `PATH` are Pi 1.10.0 and Codex 0.173.0. Use a disposable machine or prefix to install specific versions, not a production profile. The manually dispatched **Terminal acceptance** GitHub workflow installs these versions on a Windows runner. Its `modules` input accepts `all`, `tui` or a comma-separated list and it retains evidence for seven days.

```powershell
npm ci --prefix tools
node tools/accept.mjs --help
node tools/accept.mjs                           # full gate
node tools/accept.mjs --only tui                # real terminals only
node tools/accept.mjs --only pi-route,pi-ipc    # one risk across two boundaries
node tools/accept.mjs --only dsh-native-tui    # requires an installed DSH CLI on PATH
```

The runner builds both debug executables with the locked workspace dependencies. `--no-build` reuses existing matching debug binaries; fixture executables are still resolved by Cargo. The real `e` runs in a 120×36 PTY connected to its sibling `e-server`. Each case owns a temporary home, workspace, config, state and child processes. Inference uses only loopback responses, not provider credentials. Cargo and npm may need network access for installation. Use trusted local CLIs: the temporary directories are not an OS sandbox.

| Modules | What a pass establishes |
| --- | --- |
| `settings` | Help opens, Behavior navigation works, and unsupported application retry is absent. |
| `pi-handled`, `pi-command`, `pi-route` | Installed Pi handles local input, distinguishes registered and unknown commands, and routes a typed macro to a temporary model before returning to baseline. `pi-route` also checks tool-free checkpoint inference and a two-page Full access snapshot read without a prompt, using the actual HTTP requests and rendered answers. |
| `codex` | Installed Codex app-server completes two Responses API turns and the TUI displays both unique replies. |
| `antigravity-tui`, `dsh-tui` | Real TUI and service with compiled ACP peers, not installed agents. Check streamed progress and tool display, or reject an approval and send again. This is not installed CLI coverage. |
| `dsh-native-tui` (explicit) | Installed DSH ACP renders two turns with a disposable loopback Messages model and retains context between sends. |
| `pi-ipc`, `codex-ipc`, `antigravity`, `dsh-acp` | Protocol fixtures exercise the session layer, including replacement snapshots, control transfer, native task handoff and recovery. |
| `architecture`, `keys`, `rendering` | Module boundaries, input routing and transcript presentation. |

Each invocation prints an `Evidence:` directory under the system temporary directory or `--out <parent>`. `events.jsonl` records steps, changes to the rendered viewport sampled every 350 ms, and failure frames. `summary.json` records revision, dirty state, kinds, outcomes and timings. Per-module logs contain command output. Missing required tools, timeouts, failed checks and blocked cases return nonzero. Repeat the same command after integration; do not combine successes from different revisions.

### Read-only supervision

Give an observer the printed run directory. In another process a human or AI can follow a single module, including frames, without sending input to the terminal or taking session control:

```powershell
node tools/acceptance/observe.mjs <run-directory> --module pi-route --follow --frames
```

The observer writes JSON lines with the rendered text in `screen`. Without `--frames` it omits intermediate repaints; without `--follow` it reads the existing evidence once. `--module` filters the view, not the overall exit status. Inspect the specific failed step and compare it with the module log before repeating. The evidence contains local paths and synthetic transcripts; review it before sharing and delete the run directory when finished. Do not treat this as hosted-model, installed Antigravity or DSH or physical keyboard qualification.

## Pi detached model discovery

Run `node --test crates/e-server/tests/pi_model_discovery.mjs` with Node.js 24 or newer. The fixture verifies offline SDK discovery without launching Pi. Run it on macOS for the managed POSIX launcher and on Windows for the npm and managed command shims. No installed CLI or credentials are needed.

## Claude Code compatibility gate

```powershell
cargo test --locked -p e-agent --no-default-features --test claude_native
cargo test --locked -p e-agent --no-default-features --test claude_native -- --real-claude <absolute-path-to-claude>
```

The first command launches the actual local service and a deterministic stdio peer. The second runs a [qualified native CLI](../specs/runtime-and-adapters.md#claude-code-native-binding) through the same service with an isolated home, workspace and loopback Anthropic Messages fixture. It checks context, streamed text, a native write review, interruption and unauthenticated diagnostics. On 2.1.330 it also checks detached discovery without inference, deduplication of custom role aliases, a context-suffixed route, and independent effort changes observed at the loopback endpoint. On 2.1.185 it also checks one-time application tool denial and approval, capabilities, paged history retrieval and a separate side worker without application tools. The same 2.1.185 run reviews each delegation, status and cancellation call separately. It uses a deterministic DSH ACP peer, not an installed DSH CLI, and checks that Claude receives one correlated callback per completed or cancelled child and the service records both as consumed. Neither command needs a real credential or verifies hosted responses. Use the native executable (`.exe` on Windows), not a shell wrapper. Never send real prompts or credentials to the fixture.

On Windows, run the remote checks with the same isolated Messages fixture and a qualified Claude Code executable. Build the sibling service in the same Cargo profile as the Desktop test. Set the executable path for this test shell only.

```powershell
$env:EAGENT_CLAUDE_EXECUTABLE = 'C:\path\to\claude.exe'
cargo test --locked -p e-agent --no-default-features --test claude_native -- --real-claude-lan $env:EAGENT_CLAUDE_EXECUTABLE
cargo build --locked -p e-agent --bin e-server --features lan
cargo test --locked -p e-desktop --bin e-desktop -- desktop_native_gallery --ignored --test-threads=1
```

The first test interrupts QUIC during an approval and after a write but before the visitor reads its acknowledgement. The Desktop tests run two drivers through the live command and event interfaces. While a write awaits approval, the host takes control and edits the first line of a queued message. The visitor takes control back and edits it again. Both must preserve a trailing literal attachment example, with and without a real upload. They approve the write, verify the resulting native prompt, delete the source of a gallery image, then restart the service and both drivers to check paged history and visitor storage. These tests use loopback. They do not exercise native window input, discovery or the [two-device LAN setup](development.md#lan-workspaces).

## Native LAN pairing acceptance

Build matching Preview clients and services on Windows x64 and Apple Silicon macOS: `cargo build --locked --release -p e-agent -p e-desktop --bin e-server --bin e-desktop --features e-agent/lan,e-desktop/preview`. Follow the [LAN setup](development.md#lan-workspaces) with separate state and configuration roots and isolated projects. Swap the host and visitor roles between the physical machines. Across the two directions, pair through discovery with a generated code and through manual address entry with a custom password. Verify a rejection or cancellation, temporary access, approved listing and mount, disconnect, remembered reconnect after restart, and host revocation. Keep secrets out of screenshots and logs. The user must handle native access prompts and approval decisions. Loopback, protocol and fixture results do not establish live desktop or physical network acceptance.

## Cursor compatibility gate

```powershell
cargo test --locked -p e-agent --no-default-features --test cursor_native
```

Append `-- --desktop-discovery` to run only the detached ACP discovery check. The fixture verifies model and reasoning metadata without creating a native session or launching a browser, exhausts three retries, and recovers from a transient failure on manual refresh. It needs neither the desktop UI nor a Cursor installation.

The full gate runs the service with a local ACP peer and checks model and reasoning changes, including refusal before sending if the setter confirms the wrong effort. For the unauthenticated native startup check, set `EAGENT_CURSOR_PROBE_EXECUTABLE` to the absolute path of the [official launcher](development.md#build-and-run) and append `-- --native-unauthenticated`. The probe uses a credential-free profile and expects a sanitized refusal.

For an authenticated, prompt-free native check, set `EAGENT_CURSOR_PROBE_WORKSPACE` to an empty, already trusted workspace and append `-- --native-model-readback`. The check discovers the catalog, opens a disposable native session, verifies `gpt-6-luna` with explicit `none`, then verifies an effort-only change to `medium`. Use `EAGENT_CURSOR_PROBE_MODEL` to select another model that advertises both efforts. The check does not grant trust, initiate login or send model input.

For hosted verification, use a separately authorized Cursor profile, disposable application state and an empty workspace specifically approved for persistent trust. Verify the directory before the first send: Full access can persist trust automatically. Test Manual and Automatic in fresh directories before testing Full access. Use synthetic data for contextual turns, streaming, advertised model selection, a one-time tool review and cancellation. Check that the session settles, history reopens without dispatch and owned processes exit. Never use a project checkout for this check or copy native credentials into the test state.

## Terminal compatibility gate

Binding defaults live in [`default_key_mapping.toml`](../../crates/e-frontend/assets/default_key_mapping.toml), not in this checklist. Use the [key mapping guide](key-mapping.md) to configure and reload overrides. Automated routing success does not establish physical shortcut delivery by every terminal.

### Automated gate

Choose the relevant existing checks from this gate:

```powershell
cargo test -p e-tui --lib key_mapping
cargo test -p e-tui --lib model_marks
cargo test -p e-tui --lib quick_links
cargo test -p e-tui --lib runtime::input
cargo test -p e-tui --lib input
cargo test -p e-tui --lib runtime::controller
cargo test -p e-server --test architecture -- e_tui_has_no_native_wire
```

The gate checks platform-aware chords, removed defaults, disabled actions, protected pages and approvals, working queue order, atomic reload, Reading exit/Item return, and complete-source copy. Raw VT checks cover Windows BS/DEL/ETB handling, modified Enter, Kitty CSI-u, modifyOtherKeys, partial-Escape deadlines, bracketed paste, and Ctrl+V fallback delivery. These establish parser/router behavior, not physical terminal compatibility.

### macOS checks

For an Apple Silicon PTY run, install the pinned Pi CLI, run `npm ci --prefix tools`, then run `node tools/accept.mjs --only settings,pi-handled,pi-command,pi-route`. Leave the default macOS temporary directory in place. The runner restores the execute bit on the bundled Darwin `node-pty` spawn helper if npm omitted it. The provider is a loopback fixture, not a hosted model. The **Terminal acceptance** workflow also accepts a native runner selection.

Use `cargo run --locked -p e-agent --example input_probe` with disposable text to check the actual terminal's Ctrl+J, Shift+Enter, Command and bracketed paste events. Exit with Ctrl+C and check that normal input is restored. Unix requests keyboard disambiguation on a TTY and pops the request before leaving the alternate screen; a PTY replay cannot establish physical key delivery.

For Desktop, use an isolated configuration, state directory and workspace with the [packaged app](development.md#apple-silicon-macos). Check the native menus, marked text, multiline editing, clipboard, terminal cwd and interrupts. Verify that closing a tab keeps the app alive and quitting stops owned foreground jobs. Test microphone permission separately with consent. Neither a signature check nor synthetic speech proves microphone access.

### Manual matrix

Before claiming compatibility for a terminal family, test Windows Terminal and ConHost, macOS terminal applications, and xterm/VTE/kitty-compatible Linux terminals independently. Record the terminal version, keyboard protocol, configured host shortcuts, and observed events using the application's [`input_probe`](../../crates/e-agent/examples/input_probe.rs) example.

1. Exercise help, Reading entry, model, effort, settings, the application resume picker, save-and-close, and Preview defaults. Verify that model and effort selection in a detached e conversation changes only the pending route and does not start a native session. On macOS verify whether Command combinations reach the application.
2. Verify plain/Shift/osmain Enter are distinguishable and perform their configured actions without sending on pasted line breaks.
3. Rebind a shortcut to F1, reload, and verify the old binding stops performing that action and all subsequent hints use F1.
4. Disable application paste; verify a delivered Ctrl+V key/fallback no longer reads the clipboard, while independent bracketed text paste remains text.
5. Enter Reading with a multiline/image draft. For ordinary conversation Blocks and Items, verify PageDown/PageUp repeats 15 ordinary cursor steps, including Item-to-Block transitions and document boundaries, rather than scrolling 15 viewport rows. Focus local terminal output separately and verify fast movement scrolls that output. Disable or remap fast actions and verify no global paging fallback. Copy complete source, return from Items with Backspace, and exit with Esc/q without changing the draft.
6. Open a text editor, question, or approval and verify page-opening shortcuts do not replace it; ordinary hjklq text and explicit approval responses retain their ownership.
7. Type `@` in a draft, navigate candidates, and complete nested directories and a file. Verify acceptance does not send, Esc dismisses without changing the draft, paths with spaces are quoted, and Enter sends only after completion closes.
8. In `/model`, use Shift+A to assign and remove a mark. Mark again, reopen, browse another provider, and press `a` to select and close. Verify default `h/j/k/l/q` are reserved, conflicting reloads suppress but retain saved marks, and the Bark suffix remains visible when names are truncated.
9. Reopen a saved conversation and scroll back into older transcript pages while split Preview remains visible. Check movement and remapped or disabled `full_screen` bindings. The old execution-trace ranking view is not available in the service frontend.
10. After an answer containing URLs and workspace paths settles, check Umber `~1`…`~z` tags. Press the link-copy binding then a tag, paste elsewhere, and verify the exact target without its suffix. Check Esc cancellation, preserved draft, input ownership, tag retirement on a new turn, and remapped or disabled `global.copy_link` without the old binding falling through.

Record physical runs against the tested revision. Automated success alone does not mark this matrix complete; older observations do not establish delivery for new defaults.

## OMP ACP isolated acceptance

Build the IPC harness with `cargo test --locked -p e-agent --test omp_acp --no-run`. Pass its executable and a trusted OMP executable to `node crates/e-agent/tests/support/omp-loopback.mjs <harness> <omp>`. Repeat with a trailing `desktop` for the Desktop prompt contract. The runner creates a temporary home, workspace and local OpenAI-compatible endpoint. It switches between Manual and Full access and verifies that the same native history reaches the model after interrupting a streamed reply and a pending approval. Only synthetic data belongs in that directory. A failed run leaves it available for inspection.

For hidden Desktop tests use the installed OMP CLI and select the OMP cases. `chat-omp` checks chat and reopen. Offline `history-omp` requires model-facing search and read calls under Full access. The live runner uses Manual permissions and cannot approve OMP's tool requests. The IPC loopback also verifies that switching to Full releases a pending search and concurrent searches return directly without an approval-related background job. Use `EAGENT_OMP_ACP_EXECUTABLE` only to select an alternate launcher. The loopback uses a separate OMP profile. Review the screenshots as well as the machine verdicts. Neither harness establishes release admission.
