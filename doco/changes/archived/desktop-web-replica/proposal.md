<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T09:18:25Z completed-at=2026-12-21T08:38:40Z archived-at=2026-12-21T08:38:43Z -->
# desktop-web-replica

## Purpose
Let visitors try the desktop workspace without installing the app, sending data to an agent or connecting to the session service. A screenshot cannot demonstrate the relationship between compact activity, the conversation and Preview.

## Scope and acceptance
Build an embeddable React workspace under [website/replica](../../../../website/replica/src/DesktopReplica.tsx). Replace the old TUI homepage with a single-screen static host for the component. Keep the native fixture format intact. Vite must export static assets using the desktop's `demo.json`, gallery, fonts and theme presets at build time. Browser state and simulated replies are local to the component; the fixture transcript retains its original language. No real system operations, marketing sections, desktop wallpaper, automated tour, settings page, terminal or dictation.

Open on the search diff with only installation and GitHub actions below the fixed window. Keep scrolling inside the workspace or installation dialog. Follow the browser language initially and remember explicit language and theme choices locally. Verify that changing preferences does not reset the workspace, installation commands remain copyable and the layout fits desktop and narrow windows.

Verify the static build in a browser against the native mock at matching size. Check Ferra and light, Chinese and English controls, project search and tab switching, independent drafts and preview selection, grouped activity and folding, rich answers (including math, diagrams and charts), code changes, gallery zoom, pane resizing, model choice and interruptible local submissions. Document the build and isolation boundary.

## Result
The isolated static replica loads the shared fixture and desktop resources. `npm run build` passed. A local Chrome run against the static export exercised session navigation, independent drafts, folding, Preview, chart and diagram rendering, gallery commands, resizing, model changes, language and theme switching, interruption and background completion. The native mock and browser were compared at 1440 × 816 logical pixels. The updated homepage opens on the fixture diff. Chrome checks of the static build at widths from 320 to 1920 px verified the single-screen layout, both copy actions, language and theme persistence, and the live workspace after changing preferences. Desktop installation links to source instructions because the current published binary packages are for the terminal. Visual sign-off remains pending; the owner accepted this limitation for archival.

## Verification
The static build and Chrome interaction and layout checks passed as described above.
