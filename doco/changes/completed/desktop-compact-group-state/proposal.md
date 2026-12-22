<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T09:17:14Z completed-at=2026-12-22T09:27:55Z archived-at=- -->
# Desktop Compact group state

## Purpose
A collapsed tool group currently looks the same while work is active and after the group closes. Distinguish live work from settled history without adding rows.

## Scope and acceptance
- In Desktop Compact, show the existing working indicator in place of the collapsed chevron only for the current open group while the conversation is working. Keep the row clickable. A stopped conversation with an open group keeps the latest call and regains the chevron.
- On a group-closing message, a collapsed tool summary slides and fades from the latest call to the call count, with the number in Bark and the unit in Umber (Ferra). Remove the timer. Thoughts and temporary progress do not close the group. Do not replay the transition on history restore or with reduced motion.
- Keep manual expansion, Preview ownership, thinking-only groups, Standard mode and Mobile unchanged. Verify the live transition and use the bundled native Desktop demo to show the active and closed states.

## Result
Delivered an active disclosure indicator and a two-tone call count for closed Compact tool groups. The summary keeps its latest call when work stops without a closing message. Manual expansion, member Preview targets and the other display modes are unchanged.

Verification: Locked Desktop build, workspace formatting and all four activity row tests passed. The bundled Windows mock at 1100×760 showed a rotating, clickable indicator only on the working group's disclosure, a static indicator with reduced motion, a chevron and frozen duration after Stop, and the transition to a count without elapsed time after a new message closed the group. Historical groups showed their counts directly.
