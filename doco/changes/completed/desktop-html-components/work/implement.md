<!-- doco:managed template=v1 -->
# Implementation design

## 1. Baseline and goals

### Baseline (master @ `184922fd`)

- **Workspace root (`Cargo.toml`)**: Excludes `vendor/yummy-gpui`; `yummy-gpui` depends on `gpui-kit = "=0.11.0"` which pulls `gpui-pre = "=0.3.14"`. `e-desktop` also depends on `gpui-pre-windows = "=0.3.14"` (Windows) and `gpui-pre = "=0.3.14"` (dev).
- **Rich Markdown (`crates/e-native-ui/src/content/rich.rs`, `crates/e-desktop/src/content/rich.rs`)**:
  - `e_native_ui::content::rich::Host` allows `e-desktop` to hook links and nested tables while keeping `e-native-ui` independent of platform/runtime/desktop crates (so `e-mobile` compiles cleanly).
  - `Block` (`MarkdownPlugin`) handles `Node::Code` (`echart`, `mermaid`, and `fence::fence`) and `Node::Math`. `chart::model::parse` verifies closed backtick/tilde fences before promotion.
  - `e_native_ui::components::copy::block_copy` wraps blocks with hover copy controls.
- **Theme (`crates/e-native-ui/src/theme.rs`, `crates/e-desktop/src/desktop.rs`)**:
  - `theme::Themes` loads embedded `ferra.toml`, `dark.toml`, `light.toml` merged with optional `desktop-theme.toml` overrides into 25 `u32` `Colors` and 6 `u8` `Radius` fields.
  - `Desktop::change_theme` and `desktop/setup.rs` call `theme::apply(preset, cx)`.
- **Prompts & local IPC (`crates/e-runtime/src/prompt.rs`, `crates/e-runtime/src/shared_session.rs`, `crates/e-runtime/src/local_ipc.rs`, `crates/e-desktop/src/prompts.rs`, `crates/e-desktop/src/ui/menus/settings/prompts.rs`, `crates/e-server/src/prompts.rs`, `crates/e-server/src/shared_session.rs`, `crates/e-client/src/local.rs`)**:
  - `Settings` has `enabled`, `delegation`, `background`, `chart`, `common`, `desktop`, `tui`.
  - `e-server::prompts::Authority::validate_bundle` strictly checks ordered section IDs (`desktop.image`, optional `desktop.chart`, optional `desktop.custom`).
  - `local_ipc::PROTOCOL_VERSION` is currently `59`.
- **Application tool bridge (`crates/e-server/src/delegation/bridge.rs`, `crates/e-server/src/delegation/bridge/mcp.rs`, `crates/e-server/src/shared_session/actor/tasks.rs`, `crates/adapters/e-adapter-pi/src/subagents.mjs`)**:
  - Shared MCP parents (`Codex`, `Antigravity`, `Dsh`, `Claude`, `Cursor`) get tools from `mcp::tools(targets, Scope::SharedMcp(_))`.
  - Shared Pi parents register equivalent tools in `subagents.mjs` calling `bridgeCall(action, owner, args, signal)`.
- **Prototype reference**: `G:\MyProjects\Rust\e-agent_worktrees\webview\webview-demo\` contains working DirectComposition + WebView2 + `snapshot.rs` + `overdraw.patch` proof-of-concept code.

### Goals

Deliver every requirement in [html-components.md](specs/html-components.md) (`R1`–`R6`, `AS-1`–`AS-8`) while preserving crate boundaries (`e-native-ui` stays free of WebView2/runtime, `e-server` stays free of GUI crates, `vendor/yummy-gpui` remains unmodified).

## 2. Overall approach

```text
Agent reply Markdown (```html component ... ```)
   │
   ▼
e-native-ui::content::rich::Block<H>
   │ closed fence + tokens("html","component") + <= 256 KiB + not in table
   ▼
Host::html_component(id, source, window, cx)
   ├── Non-Windows / e-mobile / table / WebView2 unavailable ──► None ──► fence::fence("html")
   └── Windows e-desktop ──► Some(HtmlComponentView)
                               ├── Hover bar ABOVE bounds (-top) ──► Toggle Source/Preview + Copy
                               ├── Source mode ──► fence::fence("html") (detaches visual)
                               └── Preview mode ──► WebViewPool (Global)
                                                     ├── Shared ICoreWebView2Environment3
                                                     ├── Per-HWND IDCompositionDevice + Target + RootVisual
                                                     ├── Child IDCompositionVisual per live instance (cap = 4)
                                                     ├── Auto-height via validated e:height web message
                                                     ├── Strict CSP + WebResourceRequested + NavigationStarting block
                                                     ├── Theme CSS vars + hot-reload via ExecuteScript
                                                     └── window.observe_overdraw ──► Live vs pre-cached RenderImage

Desktop theme apply / connect
   ──► ClientMessage::PublishTheme(ComponentTheme)
   ──► e-server Registry::component_theme (RwLock<ComponentTheme>, default Ferra)
   ──► Agent calls e_component_guide (MCP or Pi companion)
   ──► Action::ComponentGuide ──► e_runtime::component_theme::render_guide(&theme)
```

### Module ownership

| Crate | New / modified modules | Responsibility |
|---|---|---|
| `vendor/gpui-pre` + root `Cargo.toml` | `vendor/gpui-pre/src/window.rs`, `[patch.crates-io]` | Provide `Window::observe_overdraw` without modifying `vendor/yummy-gpui`. |
| `crates/e-runtime` | `src/component_theme.rs`, `src/prompt.rs`, `src/shared_session.rs`, `src/local_ipc.rs` | Pure `ComponentTheme` data model + Ferra default + `render_guide`, `prompt::Settings::component`, `ClientMessage::PublishTheme`, `PROTOCOL_VERSION = 60`. |
| `crates/e-client` | `src/local.rs` | Add `LocalHost::publish_theme(&ComponentTheme)` helper over local IPC. |
| `crates/e-server` | `src/prompts.rs`, `src/shared_session.rs`, `src/delegation/bridge.rs`, `src/delegation/bridge/mcp.rs`, `src/shared_session/actor/tasks.rs` | Persist/validate `component` prompt setting and `desktop.component` section; store `component_theme` on `Registry`; expose `Action::ComponentGuide` / MCP tool `e_component_guide`. |
| `crates/adapters/e-adapter-pi` | `src/subagents.mjs` | Register read-only `e_component_guide` tool for `sharedParent` forwarding `action: "component_guide"`. |
| `crates/e-native-ui` | `src/content/rich.rs`, `src/content.rs` | Closed `html component` fence recognition (`parse_html_component`), `Host::html_component` hook on `Block<H>`, keep `Table` using `()` for nested code fences, add label entries for component toggle/copy if needed. |
| `crates/e-desktop` | `Cargo.toml`, `src/content/rich.rs`, `src/content/html_component.rs` (+ Windows submodule `src/content/html_component/windows.rs`), `src/prompts.rs`, `src/ui/menus/settings/prompts.rs`, `src/desktop.rs`, `src/live.rs`, `src/port.rs`, `src/demo.rs`, `src/theme.rs` | Windows WebView2 DirectComposition pool, sandbox, CSS injection & hot-reload, hover Source/Preview + Copy controls, `desktop.component` prompt + toggle, live theme IPC publication. |

## 3. APIs and data model

### 3.1 `vendor/gpui-pre` patch (`Window::observe_overdraw`)

Exact method added to `impl Window` in `vendor/gpui-pre/src/window.rs` (copied from verified prototype `overdraw.patch`):

```rust
pub fn observe_overdraw(
    &self,
    bounds: Bounds<Pixels>,
    cx: &mut App,
    report: impl FnOnce(bool, &mut Window, &mut App) + 'static,
) {
    let start = self.next_frame.scene.len();
    let area = bounds.intersect(&self.content_mask().bounds).scale(self.scale_factor());
    self.defer(cx, move |window, cx| {
        let covered = !area.is_empty()
            && window
                .rendered_frame
                .scene
                .paint_operations
                .iter()
                .skip(start)
                .any(|op| {
                    let crate::scene::PaintOperation::Primitive(p) = op else {
                        return false;
                    };
                    !p.bounds()
                        .intersect(&p.content_mask().bounds)
                        .intersect(&area)
                        .is_empty()
                });
        report(covered, window, cx);
    });
}
```

Root `Cargo.toml`:
- Add `"vendor/gpui-pre"` to `workspace.exclude`.
- Add:
  ```toml
  [patch.crates-io]
  gpui-pre = { path = "vendor/gpui-pre" }
  ```

### 3.2 `e-runtime::component_theme`

```rust
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentTheme {
    pub preset: String,       // "ferra" | "dark" | "light"
    pub light: bool,
    pub colors: ComponentColors,
    pub radius: ComponentRadius,
}
```
- `ComponentColors` holds all 25 semantic hex strings (`#RRGGBB`) matching `e-native-ui::theme::Colors`.
- `ComponentRadius` holds `xs`, `sm`, `md`, `lg`, `xl`, `xxl: u8`.
- `Default for ComponentTheme` returns built-in Ferra values matching `crates/e-native-ui/assets/themes/ferra.toml`.
- `ComponentTheme::validate(&self) -> Result<(), &'static str>` checks preset length, valid `#RRGGBB` format for all 25 colors, and `0..=32` for radii (defends IPC boundary).
- `pub fn render_guide(theme: &ComponentTheme) -> serde_json::Value` returns a structured JSON object containing:
  - `syntax`: fence format (```` ```html component ````; any fence info containing both `html` and `component`, closed fence, max 256 KiB).
  - `rendering`: inline full-width, auto-height clamped `120..=640` logical px, rounded corners (`var(--e-radius-lg)`), no default border or drop shadow, transparent/seamless `var(--e-panel)` canvas.
  - `sandbox`: inline HTML/CSS/JS allowed; external network requests, CDN assets, links/navigations, popups, and local files are blocked; self-contained SVG/Canvas/CSS/JS only.
  - `theme`: `{ preset, color_scheme, colors: { "--e-bg": "#...", ... }, radii: { "--e-radius-xs": "4px", ... } }` with human-readable role descriptions for key tokens (`--e-panel` transcript canvas, `--e-bg` recessed/code surface, `--e-surface` elevated card surface, `--e-border` subtle divider, `--e-text` / `--e-text-secondary` / `--e-text-muted`, `--e-accent`, `--e-success` / `--e-warning` / `--e-error`, `--e-diff-added` / `--e-diff-removed`).
  - `guidelines`: concise best practices (use `var(--e-*)` instead of hardcoded colors so theme switching works live; avoid `height: 100vh`; avoid outer box borders/shadows unless explicitly requested; use semantic typography and compact vertical rhythm).

### 3.3 `e-runtime::prompt` and IPC

- `e_runtime::prompt::Settings`: add `pub component: bool` (defaults to `true` in `Default::default()`).
- `e_runtime::shared_session::ClientMessage`: add:
  ```rust
  PublishTheme {
      theme: crate::component_theme::ComponentTheme,
  },
  ```
  Server validates `theme.validate()`, updates `Registry.component_theme`, and sends `Ok::<(), String>(())` (or `ServerMessage::Ack` / unit result matching `ReadPrompts` one-shot connection pattern).
- Bump `e_runtime::local_ipc::PROTOCOL_VERSION` from `59` to `60`.
- `e_desktop::port::Command`: add `PublishTheme(e_runtime::component_theme::ComponentTheme)`. Desktop dispatches it on initial connection and inside `change_theme` / setup theme changes; `live.rs` forwards it via `host.publish_theme(&theme).await` (non-fatal on transient disconnect, re-published on reconnect/startup).

### 3.4 `e-server` & Pi companion (`e_component_guide`)

- `delegation::bridge::Action`: add `ComponentGuide`.
- `delegation::bridge::mcp`:
  - Register tool `e_component_guide` in `tools(targets, scope)` when `matches!(scope, Scope::SharedMcp(_))` with empty properties `{}` and annotations `{"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}`.
  - Parse `"e_component_guide"` in `tool_call` (validating `EmptyArgs`) -> `Ok(Action::ComponentGuide)`.
- `crates/adapters/e-adapter-pi/src/subagents.mjs`:
  - Under `if (sharedParent)`, register `tool("e_component_guide", "component_guide", "Return complete authoring guidelines, sandbox rules, CSS custom properties, and active desktop theme semantic colors for ```html component blocks.", {}, [])`.
- `crates/e-server/src/shared_session/actor/tasks.rs`:
  - Permit `Action::ComponentGuide` under `allowed` (same as `Action::Capabilities`).
  - Handle `Action::ComponentGuide` by reading the current `ComponentTheme` from `Registry` (passed into `Actor` as `Arc<RwLock<ComponentTheme>>`) and returning `Ok(e_runtime::component_theme::render_guide(&theme))`.
- `crates/e-server/src/prompts.rs`:
  - In `validate_bundle` for `Frontend::Desktop`: push `"desktop.component"` after `"desktop.chart"` when `settings.component` is true.
  - In `save_at`:
    - Desktop `local` includes `before.component != after.component`.
    - TUI rejects changes to `component` alongside `enabled`, `delegation`, `background`, `chart`.
    - Macro `update!` includes `component`.

### 3.5 `e-native-ui::content::rich`

- Add fence parser helper `parse_html_component(raw: &str, lang: Option<&str>, meta: Option<&str>, body: &str) -> Option<SharedString>`:
  - Verify closed fence (reuse shared `is_closed_fence(raw)` helper extracted from `chart/model.rs`).
  - Split `lang` and `meta` on ASCII whitespace; require both `"html"` and `"component"` (ASCII case-insensitive).
  - Require `!body.trim().is_empty()` and `body.len() <= 256 * 1024`.
- Extend `rich::Host`:
  ```rust
  fn html_component(
      &self,
      _id: ElementId,
      _source: SharedString,
      _window: &mut Window,
      _cx: &mut App,
  ) -> Option<AnyElement> {
      None
  }
  ```
- Change `struct Block` to `struct Block<H>(H)` (with `Block(())` inside `inner_extensions()` so nested tables never promote HTML components, and `Block(host.clone())` in `Markdown::new(host)` — or keep `Block` parameterized so `Table` uses `Block(())` and outer `Markdown` uses `Block(host)`!).
- Note carefully: since `MarkdownExtensions` executes plugins in order, do NOT register `Block(())` before `Block(host)`. Instead, replace the static `INNER` `Block` with a helper `extensions_for(host)` where:
  - Outer `Markdown::new(host)` registers `Block(host.clone())`, `InlineMath`, `Table(host)`.
  - Nested `Table::render` registers `Block(())`, `InlineMath`.
- When `Block<H>::render` encounters an `HtmlComponent(SharedString)` node:
  - Calls `self.0.html_component(id.into(), source.clone(), window, cx)`.
  - If `Some(el)`, returns `el`.
  - If `None`, renders `fence::fence(id.into(), "html", &source, window, cx)`.

### 3.6 `e-desktop` Windows WebView2 pool and component (`crates/e-desktop/src/content/html_component.rs`)

- **Windows dependencies (`crates/e-desktop/Cargo.toml` under `[target.'cfg(windows)'.dependencies]`)**:
  - `webview2-com = "0.39"`
  - `windows = { version = "0.62", features = ["Win32_Foundation", "Win32_Graphics_Direct2D_Common", "Win32_Graphics_DirectComposition", "Win32_System_Com", "Win32_UI_Shell"] }`
- **Keying and state**:
  - Component state is keyed per rendered occurrence (`(ElementId, content_hash)` via `window.use_keyed_state` + pool registry indexed by stable key).
  - Per-component UI state (`ComponentViewState`): `show_source: bool`, `hovered: bool`, `measured_height: f32` (default `180.0`, clamped `120.0..=640.0`), `content_overflows: bool`.
- **Shared per-window DirectComposition root (`WindowComposition`)**:
  - Keyed by `HWND` (`isize`) in a GPUI `Global` `WebViewPool`.
  - Lazily creates ONE `ICoreWebView2Environment3` using a process-private temporary user data folder (`std::env::temp_dir().join(format!("e-desktop-webview2-{}", std::process::id()))`, cleaned up best-effort on drop/exit) and ONE `IDCompositionDevice`, ONE `IDCompositionTarget` (`CreateTargetForHwnd(hwnd, true)`), and ONE `root_visual: IDCompositionVisual` (`target.SetRoot(&root_visual)`).
  - If WebView2 runtime initialization fails (e.g., WebView2 not installed), records `unavailable = true` permanently for the process and immediately falls back to `None` (code block) without retrying every frame.
- **Per-instance `WebViewSlot`**:
  - Owns `visual: IDCompositionVisual`, `controller: ICoreWebView2Controller`, `composition: ICoreWebView2CompositionController`, `frames: Rc<SnapshotFrames>`, `attached: Cell<bool>`, `covered: Cell<bool>`, `theme_fingerprint: Cell<u64>`, `last_seen_frame: Cell<u64>`, `last_layout: Cell<Option<LayoutKey>>`.
  - Live attachment/detachment mutates `root_visual.AddVisual(&visual, true, None)` / `root_visual.RemoveVisual(&visual)` followed by `device.Commit()`. Never creates a second `IDCompositionTarget` on the same `HWND`.

## 4. Algorithms and rules

### 4.1 Host HTML wrapper & CSS injection

Given raw agent HTML `body` and active `ComponentTheme`:
1. Build `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';">`.
2. Build `<style id="e-theme-vars">` containing `:root { color-scheme: <dark|light>; --e-bg: ...; ... --e-radius-xxl: ...px; }`.
3. Build `<style id="e-theme-base">` with clean reset (`box-sizing: border-box`, `margin: 0`, `background: var(--e-panel)`, `color: var(--e-message)`, clean sans/mono font stacks, `overflow-x: auto; overflow-y: auto;`, styled scrollbars using `--e-activity-detail` / `--e-panel`).
4. Build trusted height-observer `<script>` (runs before user script or via `AddScriptToExecuteOnDocumentCreated`):
   - Measures `Math.ceil(Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0))` on `DOMContentLoaded`, `load`, `ResizeObserver` on `document.documentElement` / `document.body`, and `MutationObserver` (debounced via `requestAnimationFrame`).
   - Sends `window.chrome.webview.postMessage(JSON.stringify({ type: "e:height", height }))` only when height changes by >= 1px.
5. Document assembly:
   - If `body` contains `<head` (case-insensitive), inject CSP + theme styles right after the opening `<head...>` tag.
   - Else if `body` contains `<html` (case-insensitive), inject `<head>...</head>` after `<html...>`.
   - Else wrap `body` inside `<!DOCTYPE html><html><head>...</head><body>...</body></html>`.
6. On theme change:
   - Compute `theme_fingerprint` from `ComponentTheme`.
   - When a live slot's `theme_fingerprint != current_fingerprint`:
     - Update `ICoreWebView2Controller2::SetDefaultBackgroundColor` to `colors.panel` (opaque `A=255`).
     - Execute safe JS updating `document.getElementById('e-theme-vars').textContent = <json-escaped css>` (creating the `<style>` node if missing).
     - Schedule a debounced snapshot re-capture (`120ms`).

### 4.2 Scroll clipping, rounded corners, and overdraw state machine

On every frame during `canvas` prepaint/paint:
1. Compute `mask = window.content_mask().bounds` and `visible = bounds.intersect(&mask)`.
2. Mark `slot.last_seen_frame = pool.frame_seq`.
3. If `visible.is_empty()` or `show_source` is true:
   - Ensure `slot` visual is detached from `root_visual` (`RemoveVisual` + `Commit`).
   - Do not paint or forward input.
4. Otherwise (visible in Preview mode):
   - Position `visual` at physical `(bounds.left, bounds.top)` and set controller bounds `(0, 0, bounds.w, bounds.h)` so scrolling translates the visual smoothly without forcing webpage re-layout.
   - Build `IDCompositionRectangleClip` in visual-local physical coordinates for `visible` (`left = visible.left - bounds.left`, `top = visible.top - bounds.top`, `right = visible.right - bounds.left`, `bottom = visible.bottom - bounds.top`).
   - Apply corner radius `r = (radius.lg * scale).min(w.min(h) / 2.0)` to each corner whose two adjacent edges are unclipped (`top_clipped`, `bottom_clipped`, `left_clipped`, `right_clipped`), and `0.0` on clipped corners.
   - Paint cached `RenderImage` (if available) via `window.paint_image(bounds, bounds, Corners::all(px(radius)), img, 0, false)` so the GPUI scene always holds the fallback image underneath overlays and during frame transitions.
   - Call `window.observe_overdraw(bounds, cx, ...)` to decide live vs frozen:
     - `should_attach = !covered && !pool_evicted` (when `covered && has_snapshot`, detach `visual` so GPUI overlays paint above the snapshot; when `covered && !has_snapshot`, trigger immediate capture and detach once ready, or detach immediately if capture is pending).
     - Debounced snapshot pre-cache triggers: initial load (`450ms` after navigation completed), layout size/scale change (`150ms`), theme change (`120ms`), pointer release (`120ms`).
5. **Post-frame sweep**: Once per frame (via `window.defer` on the pool), detach visuals of any live slot whose `last_seen_frame < pool.frame_seq` (handles tab switches, scrolling completely out of viewport, message collapse, or Source toggle!).
6. **LRU eviction**: When a new visible slot needs a live WebView2 controller and active controllers == `MAX_LIVE_WEBVIEWS` (4), evict the least-recently-seen controller (`Close()` + `RemoveVisual`), keeping its `RenderImage` snapshot in the cache map (bounded, e.g., 16 snapshots) so scrolled-back components paint instantaneously while re-hydrating lazily on next visible frame.

### 4.3 Hover action bar placement (no false overdraw)

- Render the component wrapper as `div().relative().w_full().min_w_0()`:
  - Child 1: The WebView `canvas` (or `fence::fence` in Source mode) with `w_full()`, `h(px(height))`, `rounded(px(radius.lg))` (no border, no shadow).
  - Child 2 (visible on hover, or smoothly faded in): compact floating pill anchored **above** the top-right edge (`top(-px(26.))`, `right(px(0.))`, height `24px`, small hover bridge padding at bottom `pb(px(2.))`) containing:
    - Toggle button (`Source` / `Preview` with `Glyph::Code` / `Glyph::Eye` or existing glyphs from `e-native-ui`).
    - Copy Source button (reusing `CopyText` clipboard effect with brief "Copied" confirmation).
- Because the action pill sits strictly above `canvas` bounds, `bounds.intersect(pill_bounds)` is empty: live DirectComposition never obscures the buttons and hovering never triggers `observe_overdraw` freezing.

### 4.4 Wheel & pointer forwarding

- Forward `MouseDown` (left/right/middle), `MouseUp`, and `MouseMove` to `composition.SendMouseInput` using physical coordinates relative to `(bounds.left, bounds.top)` when the slot is attached and not frozen.
- Forward `ScrollWheelEvent` (`COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL`) **only** when `content_overflows` (`measured_height > MAX_HEIGHT - 1.0`). Otherwise let the outer GPUI transcript ScrollView scroll naturally.
- Clicking inside a live component does not start GPUI transcript text selection (`cx.stop_propagation()` on mouse down when live).

### 4.5 Prompt section & existing test alignment

- `crates/e-desktop/src/prompts.rs`:
  - `pub const COMPONENT: &str = "When an interactive widget, diagram, layout mockup, or rich visual preview helps, you may output a fenced `html component` block (any code fence whose info string contains both `html` and `component`). Before authoring your first HTML component in a session, call `e_component_guide` to read the complete authoring rules, sandbox restrictions, and current desktop theme semantic CSS variables (`--e-*`).";`
  - Register `&Provider("desktop.component", |c| c.config.component, |_| COMPONENT.into())` right after `desktop.chart`.
- Existing tests that construct or assert Desktop prompt sections (`desktop.image`, `desktop.chart`) must be updated to account for `desktop.component`:
  - `crates/e-agent/tests/antigravity_native/managed.rs`
  - `crates/e-agent/tests/pi_shared/convergence.rs`
  - `crates/e-agent/tests/support/session_v1.rs`
  - `crates/e-agent/tests/claude_native.rs`
  - `crates/e-server/src/shared_session/actor/history_tests.rs`
  - `crates/e-server/src/shared_session/actor/subscriptions.rs`
  - `crates/e-server/tests/dsh_acp/service.rs`
  - `crates/e-server/src/prompts.rs` unit tests.

## 5. Fixed decisions and discretion

### Fixed decisions (approved)
- Project-local `vendor/gpui-pre` with `[patch.crates-io]` (do NOT modify `vendor/yummy-gpui`).
- Fence match: closed fence with both `html` and `component` tokens (case-insensitive, any order), max 256 KiB, not inside tables.
- Inline transcript presentation: full width, auto-height clamped `120..=640` logical px, no default border or drop shadow, rounded corners (`radius.lg`).
- Offline self-contained sandbox: inline HTML/CSS/JS allowed; external network/navigation/new window/local file/host IPC blocked.
- Full semantic `--e-*` CSS variable injection + live hot-reload on theme switch + WebView2 `SetDefaultBackgroundColor` matching `colors.panel`.
- Hover action bar (Toggle Source/Preview + Copy Source) placed outside WebView canvas bounds to avoid Airspace/overdraw conflict.
- Shared per-HWND DirectComposition device/target/root visual with capped live WebView2 instances (`MAX_LIVE_WEBVIEWS = 4`).
- Prompt toggle `[prompt_injection].component` (default `true`) in Settings → Prompts, concise `desktop.component` prompt pointing to `e_component_guide`, live `ComponentTheme` sync over local IPC (`PROTOCOL_VERSION = 60`), and read-only `e_component_guide` tool on both MCP and Pi companion.

### Local discretion
- Exact internal helper module decomposition under `crates/e-desktop/src/content/html_component/`.
- Choice of existing `Glyph` variants for Source/Preview toggle icons in `e-native-ui`.
- Exact debounce timings (within `100..=500ms`) and snapshot cache capacity (default `16`).
- Temporary WebView2 user-data directory naming under OS temp dir and cleanup details.

## 6. Verification and documentation impact

### Verification plan

1. **Unit & contract tests**:
   - `e-runtime`: `ComponentTheme` default/validation/`render_guide` tests; `prompt::Settings` default/deserialization with `component` key (`AS-8`).
   - `e-native-ui`: `parse_html_component` tests covering tag order/case, unclosed fences, oversized bodies, table nesting exclusion, copy/markdown source preservation (`AS-1`).
   - `e-server`: `prompts::Authority` validation & save tests for `component` (Desktop editable, TUI rejected), `PublishTheme` IPC test, and `Action::ComponentGuide` MCP + Pi bridge dispatch test verifying theme updates reflect immediately (`AS-8`).
   - `e-desktop`: HTML document wrapper & CSS variable generator tests (CSP injection, full doc vs fragment, `--e-*` hex formatting, `e:height` payload validation) (`AS-5`, `AS-6`).
2. **Build & regression checks**:
   - `cargo check --workspace` (excluding `e-mobile` if Windows host cannot cross-compile iOS, verify `e-native-ui` compiles cleanly without Windows-only deps).
   - Scoped `cargo test` across `e-runtime`, `e-native-ui`, `e-server`, `e-desktop`, and updated prompt tests in `e-agent`.
3. **End-to-end Windows desktop visual & interactive acceptance**:
   - Verify rendered HTML component inside `e-desktop` (fixture or live window capture via `cutty` / hidden fixture / demo mode): verify inline rounded rendering with no border/shadow, auto-height, interactive JS state, overlay occlusion switching to snapshot and restoring live, hover Source/Preview toggle & copy, theme hot-reload (Ferra → Light → Dark), offline network block, and Settings → Prompts toggle (`AS-1`–`AS-8`).

### Current-document impact

Synchronize implemented facts before completion into:
- `doco/architecture.md`
- `doco/specs/presentation.md`
- `doco/specs/configuration-and-storage.md`
- `doco/specs/runtime-and-adapters.md`
