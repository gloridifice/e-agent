<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T05:13:50Z completed-at=2026-12-19T05:27:53Z archived-at=2026-12-21T07:25:55Z -->
# desktop-composer-reveal

## Purpose
The desktop composer keeps secondary controls prominent even while the user is reading. Make these controls easy to reach without competing with the conversation at rest.

## Scope and acceptance
Provide one desktop composer activation interface keyed by conversation. Allow consumers to read the current state and subscribe to activation and deactivation. Overlapping triggers and refreshes must not produce duplicate transitions. Keep motion separate from this state.

Hide the attachment, model, effort, permissions, context and microphone controls at rest. Reveal them on composer hover, during text composition, for 1.5 seconds after each edit, or while a composer picker is open. Focus and draft content alone must not keep them visible. Blend Send from the theme’s Bark role to its existing accent as the controls appear. Keep Stop and active recording controls available. Remove the workspace folder button from the composer only. Do not change sending, shortcuts, the terminal or website.

Fade and lift the group 8 px over 200 ms (ease out), reversing down and out over 150 ms (ease in). Reverse smoothly on rapid pointer changes, respect reduced motion, and keep the composer and transcript stationary. Verify these interactions in the native mock and update the desktop presentation contract.

## Result
Desktop now publishes per-conversation activation changes and uses the same reveal progress for the secondary controls and Send color. Folder access remains in the sidebar.

Verification: the locked desktop build, formatting, activation edge and picker focus tests passed. In a 2400 × 1600 hidden fixture, pointer and keyboard input, all three pickers, idle timeout, rapid reversal, Stop and reduced motion behaved as specified. Captured frames showed the controls moving together, a fixed editor and Send blending between #6F5D63 and #FFBC96.
