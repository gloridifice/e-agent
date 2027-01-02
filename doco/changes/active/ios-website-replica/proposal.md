# ios-website-replica

## Purpose
Provide a browser baseline for comparing future iPhone visual changes with the current native visitor without requiring a live host.

## Scope and acceptance
Add a standalone Vite prototype under `website/`. Reuse native Ferra colors, typography and marks. Compare the phone layout to simulator screenshots and the iOS source. Make pairing, devices, catalog, chat, tool Preview and model selection reachable with synthetic data. Allow desktop inspection at phone dimensions and direct use at narrow viewport sizes. Verify the main paths in a browser and type-check the website.

After comparing the baseline, iterate on the web prototype: use the project reminder icon and busy spinner, replace the composer during approval, expose Stop and AfterTurn on long press during work, and adapt the desktop Compact timeline and Settings device branches. Host details and conversation actions must open in available space without reflowing the list and dismiss on an outside tap. The desktop clock at the right of search opens a separate, searchable history page with the catalog layout. Anchor both lists at the bottom with the newest row nearest the search field. Group hidden conversations by hide date and connect each group to its date heading. Tapping anywhere on a result, including its plus, opens and restores it. Nested model picker pages retain the provider layout, replacing the agent rail with one full-height back target. Use condensed Latin text without changing Chinese or code fonts. Present Image, Clipboard image and File as large labeled buttons in one row. Verify these interactions on desktop and narrow viewports.

No native app changes, service access, real pairing or public homepage changes. This is a visual reference, not full visitor behavior or a change to native contracts.

## Result
Pending — not completed.
