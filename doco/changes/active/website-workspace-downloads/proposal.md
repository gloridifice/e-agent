<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-30T10:00:06Z completed-at=- archived-at=- -->
# website-workspace-downloads

## Purpose
The homepage still shows the earlier workspace and sends visitors to an unfiltered list of release assets. Bring the current Bot workflow and appearance controls into the public demo and make supported downloads discoverable without leaving the site.

## Scope and acceptance
Keep the Tide cover. Open a simulated Workspace Bot with multiple assignments, session navigation, delivered files, profile and memory; link to it from Details. Integrate searchable appearance settings including theme and activity layout. Preserve drafts, example links and Chinese/English demo behavior. No provider, service or native settings access.

All download entries open one localized dialog. Detect the platform, allow manual selection, list actual desktop and terminal packages from published GitHub releases including history and available Previews, and offer copyable direct and applicable package-manager commands. Do not offer updater archives or imply that package managers install historical builds. Keep a usable fallback when discovery fails. Verify wide and narrow interaction, native visual references, production build and release links. Update the static demo architecture and guide. No changes to publishing or deployment.

## Result
The public demo opens the Bot, links assignments and sample files, and includes searchable General and Appearance settings. Download opens a shared, localized release picker. The public site remains static.

Verified against a hidden 1500 × 1000 desktop mock and a production Vite build in Chromium, including desktop and phone layouts, dispatch and return, hidden Bot restoration, language changes, settings, copy handling, historical packages, simulated Preview and discovery failure. Compared 59 manual packages across 13 published releases. All nine current package URLs and SHA256SUMS returned HTTP 200 on HEAD requests. No deployment or installation was performed.
