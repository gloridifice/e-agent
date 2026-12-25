<!-- doco:managed template=v1 -->
# Execution tasks

- [x] 1.1 Vendor `gpui-pre 0.3.14` with `Window::observe_overdraw` patch in `vendor/gpui-pre` and wire `[patch.crates-io]`
  - Design: [implementation](implement.md#31-vendorgpui-pre-patch-windowobserve_overdraw)
  - Acceptance: `vendor/gpui-pre` contains `gpui-pre 0.3.14` plus the `observe_overdraw` method in `src/window.rs`, root `Cargo.toml` excludes `vendor/gpui-pre` and patches `gpui-pre`, `vendor/yummy-gpui` is untouched, and `cargo check -p e-desktop` compiles cleanly.

- [x] 1.2 Add `ComponentTheme`, `prompt::Settings::component`, and `PublishTheme` IPC in `e-runtime` and `e-client`
  - Design: [implementation](implement.md#32-e-runtimecomponent_theme), [implementation](implement.md#33-e-runtimeprompt-and-ipc)
  - Acceptance: `e_runtime::component_theme` provides `ComponentTheme` (25 semantic colors + 6 radii, Ferra default, strict validation) and `render_guide`; `prompt::Settings::component` defaults to `true`; `ClientMessage::PublishTheme` bumps `PROTOCOL_VERSION` to `60`; `e-client` exposes `publish_theme`; unit tests pass (`AS-8`).

- [x] 1.3 Wire `component` prompt persistence, live theme registry, and `e_component_guide` tool in `e-server` and `e-adapter-pi`
  - Dependencies: 1.2
  - Design: [implementation](implement.md#34-e-server--pi-companion-e_component_guide)
  - Acceptance: `e-server::prompts` validates/persists `component` and `desktop.component` (Desktop-only toggle); `Registry` stores `component_theme` updated by `ClientMessage::PublishTheme`; both MCP (`mcp.rs`) and Pi companion (`subagents.mjs`) expose read-only `e_component_guide` returning live theme semantic colors and authoring guide; updated prompt tests and new `e_component_guide` tests pass (`AS-8`).

- [x] 2.1 Add closed `html component` fence recognition and `Host::html_component` hook in `e-native-ui`
  - Dependencies: 1.1
  - Design: [implementation](implement.md#35-e-native-uicontentrich)
  - Acceptance: Closed fences whose info tokens contain both `html` and `component` (case-insensitive, any order, `<= 256 KiB`, not inside tables) invoke `Host::html_component` and fall back to `fence::fence("html")` when `None`; unclosed/oversized/table-nested fences remain code blocks; original Markdown and copy source remain unchanged; unit tests pass (`AS-1`).

- [x] 3.1 Implement Windows WebView2 DirectComposition pool, sandbox, CSS injection, hot-reload, and auto-occlusion in `e-desktop`
  - Dependencies: 1.1, 1.2, 2.1
  - Design: [implementation](implement.md#36-e-desktop-windows-webview2-pool-and-component-cratese-desktopsrccontenthtml_componentrs), [implementation](implement.md#4-algorithms-and-rules)
  - Acceptance: Windows `e-desktop` renders inline HTML components with shared per-HWND DirectComposition root visual, capped live pool (`MAX_LIVE_WEBVIEWS = 4`), scroll clipping, rounded `radius.lg` corners, no default border/shadow, auto-height clamped `120..=640` px via validated `e:height`, strict offline CSP + WebView2 network/navigation/popup/permission blocking, theme `--e-*` CSS injection + live hot-reload without page reload, `observe_overdraw` automatic snapshot switching with pre-caching, hover Source/Preview toggle + Copy Source outside canvas bounds, and graceful code-block fallback when WebView2 is unavailable (`AS-1`, `AS-2`, `AS-3`, `AS-4`, `AS-5`, `AS-6`, `AS-7`).

- [x] 4.1 Wire Desktop `desktop.component` prompt guidance, Settings → Prompts toggle, and live theme IPC publishing
  - Dependencies: 1.2, 1.3, 3.1
  - Design: [implementation](implement.md#33-e-runtimeprompt-and-ipc), [implementation](implement.md#45-prompt-section--existing-test-alignment)
  - Acceptance: `crates/e-desktop/src/prompts.rs` publishes `desktop.component` when `settings.component` is enabled; Settings → Prompts exposes the HTML component toggle and shows the built-in template under View templates; Desktop publishes resolved `ComponentTheme` on startup/connect and on theme changes (`AS-6`, `AS-8`).

- [x] 5.1 Run end-to-end verification, update affected current Doco contracts, and complete the change
  - Dependencies: 1.3, 2.1, 3.1, 4.1
  - Design: [implementation](implement.md#6-verification-and-documentation-impact)
  - Acceptance: Scoped Rust unit/integration tests pass across `e-runtime`, `e-native-ui`, `e-server`, `e-desktop`, and affected `e-agent` tests; Windows desktop visual/interactive verification covers `AS-1`–`AS-8` with recorded evidence; `doco/architecture.md`, `doco/specs/presentation.md`, `doco/specs/configuration-and-storage.md`, and `doco/specs/runtime-and-adapters.md` are synchronized; `doco check desktop-html-components` passes and the change is completed per `doco` rules.

## Verification
Windows x64 (MSVC), WebView2 159.0.4402.78. Build and tests used the locked Cargo graph and local caches.

- `cargo check --offline -p e-desktop` and `cargo build --locked --offline -p e-desktop --bin e-desktop` passed.
- `cargo test --locked --offline -p e-runtime -p e-native-ui -p e-server -p e-desktop --lib --bin e-desktop component` passed: resolved tokens and validation, fence recognition and byte limit, document defaults and height message validation.
- `cargo test --locked --offline -p e-server --lib prompts::tests` and `cargo test --locked --offline -p e-server --test dsh_acp` passed. The prompt save test covers persistence and denial of Terminal edits.
- `cargo test --locked --offline -p e-agent --no-default-features --test antigravity_native --test pi_shared --test claude_native`: the Antigravity executable passed, including a live MCP guide read before and after local IPC publication. The first run stopped at Claude's stale fixture bundle; after updating it, `--test claude_native --test pi_shared` passed, including the Claude guidance toggle and Pi companion guide/invalid-argument checks. The Pi callback-delegation and convergence cases also passed separately.
- `cargo fmt --all --check`, `node --check crates/adapters/e-adapter-pi/src/subagents.mjs` and `cargo clippy --locked --offline -p e-runtime -p e-client -p e-native-ui -p e-server -p e-desktop --all-targets --no-deps` passed; Clippy reported existing server/runtime warnings. Desktop Clippy was repeated after the fixture change. Normal dependency trees show no runtime/WebView2 in `e-native-ui` and no GPUI/WebView2 in `e-server`. The iOS mobile graph check passed. `vendor/yummy-gpui` is unchanged.

Native desktop verification used the [HTML components fixture](../../../../../crates/e-desktop/fixtures/html-components.json) and an isolated loopback variant. Screenshots and command logs were retained locally under `%TEMP%/e-html-check`.

- **AS-1:** In one hidden session, the same streamed `component HTML` reply showed highlighted source before fence closure (`stream-open.png`), then the rendered heading and button (`stream-closed.png`). The parser test also covers mixed case and the exact UTF-8 size boundary; nested tables use the non-promoting renderer.
- **AS-2–AS-4:** A visible native window at 125% scale showed the rounded, borderless preview and responsive button/slider (counter 0 → 1, slider 50 → 93). Settings painted over the component cleanly, and closing it restored interaction and the page state. Hover exposed Source and Copy source above the canvas; Source showed highlighted HTML and Preview restored the widget. A hidden fixture showed the copy confirmation and pasted HTML without fences through the private clipboard.
- **AS-5:** A live loopback control request reached an accepting listener; the preview's fetch and image attempts reached it zero times. Clicking Popup and Navigation in the visible window left the component and its state in place with no new window.
- **AS-6:** Ferra → Light → Dark changed the theme-backed button and surfaces while retaining counter 1 and slider 93. The MCP fixture observed the updated exact accent and radius on the already bound parent.
- **AS-7:** Scrolled through seven cards across both ends of the transcript. The tall card showed its own scrollbar; wheel input on a short card scrolled the transcript. Captures showed clipped partial cards and themed corner radii, with no second-target error. Returning to the first conversation after exercising the pool re-created the evicted page. The four-controller ceiling is enforced before creation, including pending controllers.
- **AS-8:** Settings showed the initial enabled switch, saved it off in the fixture, and displayed the built-in template. Service tests separately verified durable config writes and the native prompt with guidance omitted; MCP and Pi bridge tests exercised the guide without a hosted model.

Current architecture, presentation, configuration and runtime contracts were synchronized. No other active change targets the component fence or palette publication.
