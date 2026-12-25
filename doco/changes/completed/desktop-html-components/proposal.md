<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-25T07:17:00Z archived-at=- -->
<!-- doco:managed template=v1 -->
# desktop-html-components

## Purpose

Desktop replies currently support Markdown, formulas, Mermaid diagrams, and a narrow Vega-Lite chart subset. When an agent needs to present interactive widgets, spatial explanations, custom layouts, or rich visual previews, static diagrams and ASCII approximations are insufficient. Earlier prototype experiments in the sibling `webview` worktree confirmed that Windows WebView2 DirectComposition paired with GPUI's `Window::observe_overdraw` hook and pre-cached snapshots can embed interactive HTML/CSS/JS inside GPUI windows without modifying `yummy-gpui`, while automatically yielding to arbitrary GPUI overlays (menus, tooltips, popovers, dialogs).

This change integrates inline HTML preview components directly into `e-desktop` (project-local, without modifying `yummy-gpui`), adds a project-local `gpui-pre` overdraw patch, injects theme-matched semantic CSS variables with live theme hot-reload, and updates prompt injection plus an `e` application tool so agents can inspect the full authoring guide and current desktop semantic color palette before generating components.

## Scope and acceptance

### Deliverables

1. **Project-local GPUI overdraw patch (`vendor/gpui-pre`)**: Vendor `gpui-pre 0.3.14` with the `Window::observe_overdraw` read-only scene-order observation method and patch it via root `Cargo.toml` `[patch.crates-io]` so `cargo build` works out of the box without altering `vendor/yummy-gpui`.
2. **Markdown `html component` recognition and fallback**: Recognize closed, bounded fenced code blocks whose info string contains both `html` and `component` tokens (case-insensitive, any order). Unclosed streaming fences, oversized blocks, blocks nested inside tables, non-Windows platforms, and hosts without WebView2 runtime fall back cleanly to ordinary syntax-highlighted HTML code blocks. Original Markdown and copy source remain intact.
3. **Windows inline WebView2 component in `e-desktop`**:
   - Render inline in the conversation transcript with auto-fitted height clamped to `120..=640` logical pixels (internal scroll only when content exceeds the cap), no default border or drop shadow, and rounded corners matching the theme (`radius.lg`).
   - Use a shared per-window DirectComposition device/target/root visual with per-component child visuals, scroll-viewport clipping, automatic overdraw detection (`observe_overdraw`) with pre-cached `RenderImage` snapshots, and a bounded live-instance pool with offscreen detachment and LRU eviction.
   - Enforce an offline self-contained sandbox: allow inline HTML/CSS/JS; block external network requests, navigation, new windows, downloads, permissions, host objects, DevTools, and default context menus; accept only validated internal height messages.
   - Provide a hover action bar positioned outside the WebView canvas bounds to toggle Preview/Source and copy raw HTML source without triggering false overdraw freezes.
4. **Theme CSS injection and live hot-reload**: Pre-inject theme-matched background color, `color-scheme`, `--e-*` semantic color variables, and `--e-radius-*` tokens; set WebView2 default background color to prevent flashes; hot-update injected CSS variables and snapshot caches on desktop theme switches without reloading page JavaScript state.
5. **Prompt injection, Settings toggle, and `e_component_guide` tool**:
   - Add `[prompt_injection].component` (default `true`) in `e-runtime` / `e-server` / `e-desktop`, with a toggle and built-in template preview in Settings → Prompts.
   - Publish a concise `desktop.component` guidance section instructing agents to use ```` ```html component ```` and call `e_component_guide` to fetch the complete authoring specification and live semantic theme colors.
   - Publish resolved desktop theme palettes over local IPC to `e-server` (defaulting to Ferra when unpublished) and expose read-only `e_component_guide` on both the MCP bridge and Pi companion.

### Non-goals

- Modifying `vendor/yummy-gpui` or publishing a reusable external `yummy-webview` crate.
- Adding WebView embedding to `e-mobile`, `e-tui`, macOS, or Linux in this change (non-Windows platforms retain clean code-block fallback).
- Opening HTML components in the side Preview panel or allowing external network/CDN fetches inside agent-generated HTML.
- Enabling arbitrary host-to-HTML IPC or exposing workspace/filesystem capabilities to rendered HTML.

### Observable acceptance

- A closed fenced block with `html` and `component` tokens renders interactively inline on Windows with rounded corners, no default border/shadow, theme-matched background, auto-height within `120..=640` px, and working mouse/wheel interaction.
- Opening any GPUI overlay (Settings, model picker, context menu, tooltip) over an HTML component automatically switches it to its rounded snapshot without occlusion artifacts and restores live rendering when the overlay closes.
- Switching desktop themes (Ferra / Dark / Light) updates rendered HTML component CSS variables live without losing JavaScript state, and `e_component_guide` immediately reflects the active theme's resolved semantic hex colors.
- External network requests, link navigations, popups, and permission prompts inside component HTML are blocked.
- Hovering reveals Copy Source and Source/Preview toggle controls; toggling to Source shows syntax-highlighted HTML and toggling back restores Preview; unclosed streaming blocks stay code until closed.
- Settings → Prompts exposes the HTML component guidance toggle, persists `[prompt_injection].component`, and gates the `desktop.component` prompt section without disabling local rendering of HTML components.
- Scoped unit/integration tests and Windows desktop verification pass, and affected contracts in `doco/architecture.md`, `doco/specs/presentation.md`, `doco/specs/configuration-and-storage.md`, and `doco/specs/runtime-and-adapters.md` are synchronized.

### Intended contract changes

- `doco/specs/presentation.md`: Document inline `html component` Markdown block rendering, sizing, visual chrome, sandbox, hover toggle/copy, fallback, and prompt toggle behavior.
- `doco/specs/configuration-and-storage.md`: Add `component` (default `true`) under `[prompt_injection]`.
- `doco/specs/runtime-and-adapters.md`: Document `desktop.component` prompt section, local IPC theme publication, and the read-only `e_component_guide` application tool.
- `doco/architecture.md`: Update `e-desktop` presentation note to reflect project-local Windows WebView2 HTML components and vendored `gpui-pre` overdraw observation patch.

## Result
Delivered Windows inline HTML components with an offline WebView2 pool, code fallback, source controls, theme hot-reload and native overlay snapshots. Desktop prompt settings and the MCP/Pi guide use the resolved palette from same-user IPC v60. Scoped Rust and bridge tests, formatting, Clippy, dependency checks, and the Windows fixture and native window checks passed. Desktop and its local service must run the same IPC version.
