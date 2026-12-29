<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-29T08:43:33Z completed-at=- archived-at=- -->
# desktop-demo-responsiveness

## Purpose
The native Desktop mock stutters during ordinary navigation and chart scrolling. Reduce the cost of drawing the same content, including in the development build used for local demos.

## Scope and acceptance
Profile the bundled Windows mock and reduce measured layout and paint costs in shared rendering paths. Keep debug assertions and application debuggability. Keep the same conversations, controls, animations and chart data; use solid grid lines to avoid drawing hundreds of individual dashes. Do not modify the website, fixture contents, service, renderer dependencies or public contracts.

Compare repeated hidden-window draws and interactions before and after on the same machine and viewport in development and release profiles. Verify sidebar hover, conversation switching, scrolling and interactive charts visually. Report scene construction separately from displayed frame rate.

## Result
Pending — not completed.
