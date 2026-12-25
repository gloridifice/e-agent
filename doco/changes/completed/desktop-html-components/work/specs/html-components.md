<!-- doco:managed template=v1 -->
# Change target specification: Desktop HTML components

## Scope and current contracts

This specification defines target contracts for inline HTML preview components in `e-desktop`, theme-synchronized CSS injection, prompt injection guidance, and the read-only `e_component_guide` application tool. It is a change target, not yet an implemented project contract.

Related current contracts:
- [presentation.md](../../../../../specs/presentation.md) (Native desktop workspace, Native desktop charts, Prompt injection feedback)
- [configuration-and-storage.md](../../../../../specs/configuration-and-storage.md) (Prompt injection, Desktop theme)
- [runtime-and-adapters.md](../../../../../specs/runtime-and-adapters.md) (Shared session IPC, Parent prompt registration, Delegation / application bridge tools)
- [architecture.md](../../../../../architecture.md) (Workspace crate ownership)

Non-goals: `yummy-gpui` API changes, `e-mobile` / `e-tui` WebView rendering, macOS/Linux WebView backends, side-panel Preview HTML tabs, external network access from component HTML, and arbitrary JS-to-host IPC.

## Requirements

### R1. Markdown recognition and fallback

1. A standalone fenced code block (backtick or tilde fence of length >= 3) is recognized as an HTML component if and only if:
   - The fence is closed (closing line consists solely of at least the opening count of the same fence character, trimmed).
   - Its combined info string (`lang` and `meta` tokens separated by ASCII whitespace) contains both `html` and `component` (ASCII case-insensitive, any order, other tokens permitted).
   - Its body is non-whitespace and `<= 256 * 1024` UTF-8 bytes.
2. Code blocks nested inside Markdown tables are not promoted to HTML components and stay ordinary code blocks.
3. Unclosed streaming fences, empty/oversized blocks, blocks in `e-mobile` or non-Windows builds, blocks in hosts where WebView2 initialization fails, and blocks toggled to Source view render as ordinary syntax-highlighted `html` code blocks.
4. Whole-reply copy, block source copy, and stored transcript history always preserve the original HTML body / Markdown fence unmodified.

### R2. Inline presentation, sizing, and hover actions

1. Recognized HTML components render inline in the transcript at full message content width (`w_full()`), with **no default border** and **no drop shadow**, clipped to rounded corners using the active desktop theme's `radius.lg`.
2. Component height starts at a compact default (`180` logical px) and auto-fits measured document content height, clamped to `120..=640` logical px. Content taller than `640` logical px scrolls internally within the component; content that fits does not capture outer transcript wheel scrolling.
3. Hovering a component reveals a compact action bar positioned outside the WebView canvas rectangle (so live DirectComposition rendering neither hides the buttons nor triggers overdraw freezing) offering:
   - Toggle between **Preview** and **Source** (showing the syntax-highlighted `html` fence when in Source mode).
   - **Copy source** (copies the raw HTML body without fence delimiters).
4. Component visuals clip cleanly to `window.content_mask().bounds` while scrolling inside the transcript viewport and detach immediately when scrolled completely out of view, switched to an inactive tab, or toggled to Source mode.

### R3. Automatic overlay occlusion and resource bounds

1. `Window::observe_overdraw(bounds, cx, report)` (provided by the project-local `vendor/gpui-pre` patch) reports whether any primitive painted after the component intersects its masked screen area.
2. When covered by any GPUI overlay (menus, popovers, tooltips, modals, context menus), the component automatically detaches its live DirectComposition visual and paints its pre-cached rounded `RenderImage` snapshot inside the GPUI scene so overlays always appear above the component. When uncovered, it restores live DirectComposition rendering without reloading page state.
3. Snapshots are pre-cached after initial load, resize, theme update, and user pointer interaction using a debounced capture path so cache-hit overlay transitions avoid synchronous capture latency.
4. Multiple HTML components in one conversation share one WebView2 environment and one per-window DirectComposition device/target/root visual. Simultaneous live WebView2 controllers are bounded (default `4` per window); exceeding the cap evicts the least-recently-visible controller while retaining its latest snapshot for fast visual continuity and re-hydrating lazily when visible again.

### R4. Offline self-contained sandbox

1. Inline HTML, CSS, SVG, Canvas, and JavaScript execute inside the WebView2 instance.
2. External network requests (HTTP/HTTPS/WS/file/custom schemes outside `about:blank`, `data:`, and `blob:`) are blocked both by an injected strict Content-Security-Policy meta tag (`default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';`) and by WebView2 `WebResourceRequested` interception.
3. Post-load navigations (`NavigationStarting`), new window requests (`NewWindowRequested`), browser permission prompts (`PermissionRequested`), default context menus, DevTools, status bar, zoom control, and host objects are disabled/blocked.
4. Web messages accept only a strictly validated height-reporting JSON payload (`{"type":"e:height","height":<finite positive number>}`); all other messages are ignored and no host actions are exposed.

### R5. Theme CSS injection and live hot-reload

1. Every rendered HTML component receives a host-injected stylesheet (`<style id="e-theme-vars">` and `<style id="e-theme-base">`) before user markup styles:
   - Sets `color-scheme: dark` or `light` matching the active theme preset.
   - Defines CSS custom properties on `:root` for all 25 semantic desktop theme colors (`--e-bg`, `--e-panel`, `--e-surface`, `--e-border`, `--e-text`, `--e-text-secondary`, `--e-text-muted`, `--e-accent`, `--e-link`, `--e-link-hover`, `--e-hover`, `--e-active`, `--e-success`, `--e-warning`, `--e-error`, `--e-message`, `--e-message-secondary`, `--e-message-user`, `--e-message-user-text`, `--e-mist`, `--e-rose`, `--e-activity`, `--e-activity-detail`, `--e-diff-added`, `--e-diff-removed`) and all 6 corner radii (`--e-radius-xs` through `--e-radius-xxl`).
   - Sets clean base defaults (`box-sizing: border-box`, `margin: 0`, `background: var(--e-panel)`, `color: var(--e-message)`, system/bundled sans & mono font stacks) matching the transcript canvas so components blend seamlessly without border or shadow.
2. WebView2's controller default background color (`ICoreWebView2Controller2::SetDefaultBackgroundColor`) is set to the active theme's `panel` RGB color to eliminate white flashes on load and resize.
3. Switching the desktop theme (Ferra / Dark / Light) hot-updates `<style id="e-theme-vars">` and `SetDefaultBackgroundColor` on active WebView2 instances in-place (preserving DOM and JS state) and invalidates cached snapshots for re-capture.

### R6. Prompt injection, live theme sync, and `e_component_guide` tool

1. `e_runtime::prompt::Settings` adds `component: bool` (default `true`), stored under `[prompt_injection]` in `config.toml`. Only Desktop may edit `component`; TUI edits preserve it unchanged and reject attempts to modify it, matching `chart`.
2. Desktop Settings → Prompts adds an **HTML components / HTML 组件指导** toggle controlling `component`, and includes the built-in `desktop.component` template under **View templates**. Disabling the toggle suppresses only prompt guidance; it does not disable rendering HTML components in transcripts.
3. When `component` is enabled, Desktop publishes a concise `desktop.component` section telling the agent it may output ```` ```html component ```` blocks for interactive/custom visual components and instructing it to call `e_component_guide` to retrieve the complete authoring guidelines and current desktop theme semantic color tokens.
4. Desktop publishes its resolved `ComponentTheme` (preset name, `light` flag, all 25 `#RRGGBB` semantic colors including any `desktop-theme.toml` overrides, and 6 radii) to `e-server` over local IPC on startup/connect and whenever the active theme changes. `e-server` defaults to built-in Ferra values if no Desktop theme has been published yet.
5. `e-server` exposes read-only application tool `e_component_guide` (taking no arguments) on both the shared MCP bridge (`Scope::SharedMcp(_)`, with `readOnlyHint: true`) and the shared Pi companion (`subagents.mjs`). Calling `e_component_guide` returns structured JSON containing trigger syntax, sandbox constraints, sizing/layout guidance, CSS custom property names, and the active theme's exact resolved `#RRGGBB` values and radii.

## Boundaries, errors and compatibility

- **IPC protocol version**: Adding `ClientMessage::PublishTheme` bumps `e_runtime::local_ipc::PROTOCOL_VERSION` from `59` to `60`. Existing `config.toml` files without `component` under `[prompt_injection]` default `component` to `true` via `#[serde(default)]`.
- **WebView2 unavailability / fixture mode**: If WebView2 runtime is missing or fails to initialize, or on non-Windows targets, `Host::html_component` returns `None` and the block degrades cleanly to a highlighted HTML code block without errors or panics.
- **Remote workspaces**: Remote transcripts run the same Markdown recognition locally; component HTML remains strictly offline and never gains access to host or local files.
- **Hidden desktop fixture / tests**: Fixture runs must remain deterministic and never block waiting on external browser downloads or fail when no WebView2 runtime is available.

## Acceptance scenarios

- **AS-1 (Fence recognition & streaming fallback)**: Given a streaming assistant reply containing an unclosed ```` ```html component ```` fence, Desktop renders it as a syntax-highlighted HTML code block. Once the closing ```` ``` ```` arrives (including variant tag orders like ```` ```component HTML ````), Windows Desktop promotes it to an inline HTML component; oversized (> 256 KiB) or table-nested blocks remain code blocks.
- **AS-2 (Inline rendering, auto-height, chrome & interaction)**: Given a closed ```` ```html component ```` with an interactive HTML slider/button and no explicit CSS border/background, Windows Desktop renders it inline with rounded corners (`radius.lg`), no border or drop shadow, theme-matched `panel` background, auto-height clamped to `120..=640` px, and responsive pointer interaction.
- **AS-3 (Automatic overlay occlusion)**: While an HTML component is live in a conversation, opening a GPUI overlay (e.g., Settings dialog, model picker, or context menu) overlapping the component causes the overlay to paint cleanly above the component's rounded snapshot; closing the overlay restores live interaction without reloading JS state.
- **AS-4 (Hover controls & source toggle)**: Hovering an HTML component reveals Copy Source and Preview/Source toggle actions without freezing the live WebView. Clicking Source displays the highlighted HTML code block; clicking Preview restores the rendered component; Copy Source copies raw HTML without fences.
- **AS-5 (Offline sandbox)**: Given an HTML component attempting `fetch("https://example.com")`, loading an external `<img src="https://...">`, calling `window.open(...)`, or navigating via `location.href = "https://..."`, all network/navigation/popup attempts are blocked and no external window or navigation occurs.
- **AS-6 (Theme CSS injection & live hot-reload)**: Given an HTML component styled with `var(--e-surface)`, `var(--e-text)`, and `var(--e-accent)`, switching Desktop theme between Ferra, Dark, and Light updates the rendered colors immediately while preserving in-page JS state.
- **AS-7 (Multi-component pool & scroll clipping)**: Given a conversation with > 4 HTML components across a scrollable transcript, scrolling clips partially visible components at the transcript viewport boundary, detaches offscreen visuals, and bounds simultaneous live WebView2 controllers to the configured cap (`4`) without DirectComposition target conflicts.
- **AS-8 (Prompt toggle & `e_component_guide` tool)**: Settings → Prompts toggles `[prompt_injection].component` and saves it cleanly; `desktop.component` is included in prompt registration only when enabled; calling `e_component_guide` via MCP bridge or Pi companion returns the complete guide with the currently active desktop theme's resolved semantic hex colors (updating immediately after a desktop theme switch).

## Current-document impact

After delivery and verification, synchronize implemented behavior into:
- `doco/architecture.md` (Desktop Windows WebView2 HTML component and vendored `gpui-pre` patch note)
- `doco/specs/presentation.md` (Native desktop HTML components section + Prompt injection feedback update)
- `doco/specs/configuration-and-storage.md` (`component` key under `[prompt_injection]`)
- `doco/specs/runtime-and-adapters.md` (`desktop.component` prompt section, local IPC theme publication, and `e_component_guide` tool)
