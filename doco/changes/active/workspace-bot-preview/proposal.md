<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-26T03:58:26Z completed-at=- archived-at=- -->
# workspace-bot-preview

## Purpose
Review the look and feel of a project’s long-lived coordinator alongside ordinary conversations before changing Desktop or the session service. The coordinator assigns work to independent, user-visible main sessions, not nested child tasks.

## Scope and acceptance
Add a separate local `bot-demo.html` entry to the website replica. Keep the homepage and its default demo unchanged. Use simulated data only; do not change native contracts or connect to agents, storage, remote workspaces or other Bots. Remote and Bot-to-Bot interaction are future scope.

- Right-click a project folder to start a conversation or to add, hide or show its one Bot, shared across the project's worktrees. Adding opens the Bot with its default name and avatar. Keep the folder action available when folded, filtered to the project or out of visible conversations. Do not offer a permanent creation row, Bot deletion or Bot actions for temporary sessions.
- Right-click a Bot row to open it, edit its existing profile or hide it. Opening a menu must not select a conversation or toggle a folder. Keep menus inside the window and dismiss them on Escape or an outside click. Hiding removes the row, search result and tab, leaving another tab or the empty workspace active. Preserve history, preferences, memory and running tasks. Verify that a task can finish while hidden without revealing the Bot and that Show reopens the same Bot with its results.
- Pin the Bot above ordinary conversations. Keep the 34 px sidebar row, 20 px avatar and name. Make the eyes slightly smaller only in sidebar views, including the avatar lab. On the right, show work as a 13 px emoji followed by three 2 px dots that dip in sequence. Keep the dots still with reduced motion and expose the task description on hover and to assistive technology. Left-clicking the avatar opens a picker for five Bloom shapes and eight theme colors without selecting the conversation. Apply each project's choice to its sidebar, tab and chat avatars, including during simulated work.
- Float the avatar above the name at the center of the transcript’s top edge, without reserving a header row. Use the desktop theme and composer, right-aligned user bubbles, transient progress and full-width Markdown replies from the Bot with zoomable inline images and compact horizontal file cards. Tilt the native paper icon slightly left and let it rise above the card. Show the full filename, size, open action and a menu to copy the filename or contents. Open simulated documents for reading in the page without a download. Verify dark and light themes, compact layout and switching to ordinary tool conversations.
- Link the picker to `bot-avatars.html#bloom`. Compare only the original Bloom, round petals, four leaves, ripple and star with the same face, color and motion on the desktop panel background. Keep the chosen Ferra fill and dark facial features unchanged in both light and dark modes. Use solid colors without gradients, dimensional lighting or shadows. Distinguish idle, thinking, working, awaiting confirmation, completion, error and sleep by eye and mouth shapes even with reduced motion. Check transitions, gaze, blinking and tap reactions at enlarged, chat and 20 px sidebar sizes.
- Show assigned sessions as peers that open into normal conversations. Demonstrate dispatch, progress, follow-up, stopping and completion without exposing a tool timeline in Bot chat.
- Show assignments in the Status panel only. Keep session cards out of the transcript even when the panel is hidden. Start with sessions expanded and attachments collapsed. Selecting an attachment in Status reveals and selects its sample file in the system file manager. Neither hovering nor activating it previews its contents or changes the active panel. Keep the chat document reader independent.
- Provide a global allowed-model list with editable routing notes. Simulated assignments use enabled routes only. Verify model choices and project isolation in the browser, and run the site build. Visual approval remains with the user.

Native-only follow-up (outside the website preview): reuse the existing attachment hover preview on GPUI Bot document cards.

## Result
Pending — not completed.
