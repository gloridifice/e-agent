# Desktop style guide

Use this guide when adding or reviewing a surface in `e-desktop`. Start with the [application components](../../crates/e-native-ui/src/components.rs) and try shared controls in the [native gallery](development.md#native-desktop-windows). Keep domain actions and focus decisions in the host. The [workspace contract](../specs/presentation.md#native-desktop-workspace) describes how docks and conversations behave. This guide explains how to make them look and feel related.

## What should stand out?

Give the strongest contrast to the conversation, the draft and anything that needs an answer before work can continue. A user who looks away and comes back should be able to find the active tab, selected session and current Preview without rereading the transcript. Tool activity and secondary actions should be easy to find when needed, but quiet between uses.

For example, after a run of file edits, the answer should be easier to spot than the list of files. Group related operations compactly, keep each one selectable and show the selected operation in Preview. Avoid repeating the agent name and logo above every reply. Keep Copy and Quote subdued below the answer. Keep code blocks borderless and align the language with the code on the left. Tables use a rounded raised header, a transparent body and subtle horizontal rules. Place the Umber copy icon inside the upper-right corner of each table, code block and display formula. Fade it in only while the pointer is over that block. Reserve its space so hovering never shifts the content.

## Ferra surfaces and color

Use the resolved [desktop theme](../specs/configuration-and-storage.md#desktop-theme) for custom surfaces. The names below refer to Ferra defaults, not fixed colors. Use `xs` for inline details, `sm` for compact controls, `md` for rows and code blocks, `lg` for fields, `xl` for docks and `xxl` for bubbles and the composer.

Let spacing separate surfaces. Give the composer and menus a raised surface. Trace rounded docks, the composer, user bubbles and dialogs with a faint 2 px inset stroke using the theme foreground. Keep it inside the existing bounds without moving content. Leave list rows and code blocks unframed. The side panel shares the conversation dock’s background. Keep its compact tab strip at the bottom, away from the dock tabs at the top. Keep the add action reachable as the list grows.

| Role | Ferra reference | Where to use it |
| --- | --- | --- |
| Workspace / dock / raised | `#1B1A1D` / `#232225` / `#302E32` | Depth and grouping |
| Ink / dim | `#E8E5E9` / `#ABA5AF` | Primary text and secondary labels |
| Bark / Umber | `#6F5D63` / `#4D424B` | Quiet controls, tool details and structural marks |
| Peach | `#FFBC96` | Selection markers, primary actions and direct manipulation |

Keep empty text hints between muted and secondary text in contrast, closer to secondary. This includes search fields and the composer. Use the normal foreground for entered text, secondary for explanations and muted for unavailable actions. Do not change tool activity colors, icons or shortcut labels to tune placeholders.

Reserve status colors for meaning. Pair each with a distinct shape: a yellow ring for work in progress, a red alert for blocked work, a green check for an unseen result and a muted dot for idle or viewed sessions. Keep blocking instructions readable in the conversation even if the project tree is hidden.

Keep the bottom shortcut row on the workspace background without a border or keycaps. At default scale use a 24 px row, 12 px labels and 10 px symbols. For local hints use `link_hover` at 75% opacity for keys and `activity_detail` for text. For global hints use `activity_detail` for keys and `activity` for text. Menu chords keep their existing muted foreground.

## Alignment and density

Use a common inset for related controls. Leave more space between projects than between sessions in one project. Center the branch guide under the disclosure chevron. Anchor the selection marker to the session row instead: the guide shows ancestry, while the marker shows the current location.

Use the interface font for labels and prose. Use the configured monospace font for code, terminal output, key names and standard tool and thinking rows. Compact headers use the interface font for the action and monospace for file and command hints. Keep the action in Bark and the hint in Umber at rest. Align the cumulative time to the right in small monospace type. Keep the icon gutter aligned with the connector beside the details and gallery. Use the [transcript block margins](../specs/presentation.md#native-desktop-workspace) rather than adding outer space in individual renderers. Keep thinking, tools, progress and fold controls aligned in one compact group, with the same marker gutter for static and animated indicators. Show standard elapsed time in `activity_detail` (Bark) at the same size as the tool label. At rest use `activity_detail` for the verb and `activity` (Umber) for operands and separators. Increase contrast on hover and selection. Keep each semicolon flush against the preceding call inside its symmetrically padded target. When a group wraps, align every continuation with the first verb, leaving the marker in the first line’s gutter. Slide and resize a shared hover fill between targets, including across wrapped rows, independently of the persistent Preview selection. Fade it in on entry and out in place on exit. Tool Preview uses the monospace base size with 1.25 line spacing. Apply [desktop zoom](../specs/configuration-and-storage.md#desktop-theme) to text and line metrics together. Keep project names at regular weight and use a quiet rounded fill for atomic composer labels.

Use the shared `OptionsPopup` for menus and pickers. Align icons, left-aligned names and right-aligned monospace shortcuts across the entire list. Omit a column when no item uses it. Reserve icons for prominent actions, checked choices and destructive items. Mark destructive choices in red. When space runs short, truncate the label before crowding the shortcut or shrinking its hit target.

Keep the [composer completion list](../specs/presentation.md#native-desktop-workspace) on a raised surface without a backdrop. Use one compact line per suggestion and make the full row clickable. Place the description beside the command or skill name in a quieter interface font. Give the name priority, truncate long descriptions and show their full text on hover. Align source labels at the trailing edge and use the accent for matches. Keep filenames prominent and their parent paths quieter. Preserve the filename extension and the end of the directory when space runs short.

Keep the composer in the reading flow. In a narrow split, let the side panel yield space before squeezing the conversation. Judge the result at the width of the dock, not just the width of the window.

## Settings

Use the same [page and row components](../../crates/e-native-ui/src/components/settings.rs) in Settings and the [local network dialog](../specs/interaction-and-sessions.md#remote-workspaces). Keep leading icons muted and reserve color for status, disclosure and action feedback. On device rows with a disclosure marker, align the divider and fingerprint with the device name. Keep each project on one line, with a smaller, muted path after the name. Shorten long paths in the middle without crowding the action, and show the full path on hover.

Put the LAN sharing explanation in the parent row’s tooltip. Keep the current sharing state, project scope and pairing countdown visible. Always show the execution risk in the visitor approval dialog.

Use a filled [default button](../../crates/e-native-ui/src/components/action.rs) for property actions such as choosing a directory or restoring defaults. Give the main action a solid accent fill. Tint destructive actions and reserve solid danger fills for the final confirmation. Keep toolbar actions and navigation transparent at rest. Do not override action backgrounds at the call site: this hides hover feedback.

Match single-line fields, select triggers, adjacent actions and stepper frames with the standard [control size](../../crates/e-native-ui/src/components/surface.rs). Use the [shared input surface](../../crates/e-native-ui/src/components/input/surface.rs) for form editors, search fields, select triggers and steppers. Tint the underlying surface with the theme foreground rather than painting a fixed background. In Settings and LAN cards, keep resting controls flat. Strengthen the fill on hover and focus and soften it when disabled. Keep keyboard focus visible. Switches use a borderless track with the theme background when off and the accent when on, without a second text label for the state. Keep bounds steady and focus feedback inside the frame so scrolling parents cannot clip it. Embedded editors such as the composer retain their host's frame.

Keep a short property label and its control on one row when they fit. Wrap controls below long labels and stack full-width editors under their labels. Use a themed tooltip for routine explanations. Make the whole row a hover target, wait 500 ms and wrap at 320 px. Expose the same text on keyboard focus and as an accessibility description. Keep current values, errors and privacy or permission warnings visible. A switch has one target spanning the row, including the label. Disabled rows and unavailable stepper directions have no pointer action. Keep the value centered between equal step targets.

For contiguous segments, slide the hover and selection highlights independently. For separate choice buttons, fade each background in place over 120 ms; never slide across gaps. Crossfade a muted 5 px dot and an accent check in the same slot so labels stay still. Let choices wrap rather than clipping long labels. Keep the select popup aligned to its trigger and use the native search and option list.

Keep the page title, optional actions and close button in one row without a breadcrumb. Keep this row and navigation steady as the content scrolls. Use a segmented control for default permissions and selects for the default shell and interface language. Show each language in its own language. Use icons with labels in the sidebar, switching to labeled icon buttons with tooltips when space is tight. Group related settings in a single rounded card. Separate rows with a subtle 1 px rule from the label column to the trailing content inset. Use spacing or a quiet section heading between groups. Align headings with the card edge and leave the space after the text free of rules. In Ferra, use `panel` for both the navigation rail and page background and `surface` for the cards.

In Appearance, align primary and fallback font pickers. Keep size controls in a separate column, show both font samples together, and let the zoom grid collapse to one column. In Keyboard Shortcuts, group actions by scope and align monospace keycaps to the right. Give action names the space left by the bindings. Keep Add and More visible and equally spaced with the keycaps. Align the shortcut filter with the sidebar search. Keep search and save controls visible, mark pending edits with an accent dot and record over the list without replacing it.

## Handles

A **handle** is a visible place to grab. Use a round-ended arc centered on the upper-right dock contour for moving a group. At small or zero radii, use a short elbow so the handle stays visible and grabbable. Use a short, centered bar along an edge for resizing or restoring a dock or Preview. A horizontal split gets a horizontal bar. Keep the whole divider draggable, but paint only the bar.

| State | Color | Stroke |
| --- | --- | --- |
| Rest | Umber at 70% opacity | Normal |
| Hover | Peach | Unchanged |
| Held, including outside the hit area | Peach | Thicker on both sides of the same centerline |

Show an open hand over a dock arc and close it on press. Tabs keep the default arrow until dragging starts. Keep the hand closed throughout the drag, even beyond the source. Splitters and Preview dividers keep their resize cursors. On release or cancellation, return to the state under the pointer. The stroke never moves the surrounding content. Reuse the [shared handle styling](../../crates/e-native-ui/src/components/motion.rs) for new handles. Keep geometry and timing values in the implementation.

## Motion and review

Animate the part that changed. Fade in a batch of new text together, leaving earlier words steady. Avoid a typing effect or a flash across the whole transcript. In the project tree, fade session hover in place at 60% strength. Slide the selection marker between nearby rows, but fade it across project boundaries so it never sweeps through unrelated sessions. Dragged content follows the pointer directly.

### Independent hover and selection

Use the shared `SlidingHighlights` for Settings navigation, conversation tabs, tool activity, the two model columns and composer completion. `OptionsPopup` uses it for menus and context menus. Give each group a stable identity and each item a stable key. Paint one pair of backgrounds behind the group and clip it to the scrolling viewport. Measure the actual targets and keep labels, icons and hit areas still when animating a highlight.

- **Hover** follows the pointer without changing the active item. Fade in on entry, slide between items and fade out in place on exit. Keep tracking underneath the opaque selection so crossing it never darkens it or restarts hover.
- **Selection** follows the active item. In pickers, the second track follows keyboard focus rather than the committed value. The model check, startup default and letter mark remain independent. Browsing another provider starts the model list at its own position with fresh highlights. In Dark and Light settings, keep the navigation rail darker than the content. In Light, use `surface` for the rail and `panel` for the content. Use accent text for the active page. Opaque control selections use `active` in Desktop Light, where `activity` is text ink, and `activity` in Ferra and Dark. Use 60% of normal hover strength in Settings and tabs. For tools, use 60% of the selection opacity for hover and ease text halfway toward its selected colors over 150 ms, retaining the contrast between verb and operand.
- **Motion** redirects from the current position immediately. Move the whole fill together over 150 ms between Settings rows or wrapped tool rows. For horizontal tab and tool transitions, start the leading edge first and delay the trailing edge by 50 ms. Both edges ease out over 200 ms. With reduced motion, show the same final states immediately.

### Local transitions

Give toggle thumbs, disclosure arrows, short labels and status colors a short transition. Match an attachment card and its inline reference with the same hover progress. Fade new accessory rows in; on removal, shrink only an inert visual, never a button or a pending action. Keep labels readable and controls clickable during entrance. Keep modal closing visuals out of hit testing as soon as the modal closes. Use the same reduced-motion rule for entrance, exit and image zoom.

Do not animate dragging, wheel or touchpad scrolling, history replay, transient enqueue-before-dispatch updates or older streamed text. Update snapshot Preview directly when the latest result arrives. Keep the original text available using the header copy action; there is no source-mode footer. Stop requesting frames when a transition is settled.

To review Settings, hover Appearance, choose Keyboard Shortcuts with the keyboard and leave the pointer still. Both cues should remain visible. Move across the selected row and reverse direction mid-slide. Leaving the list should clear only hover.

Use the [desktop fixtures](development.md#native-desktop-windows) to check a busy session beside a quiet one. Try a narrow split, long labels and rapid selection changes. Drag a handle beyond its target, cancel, then repeat with reduced motion. The same selection, press and blocking cues should remain clear without animation.
