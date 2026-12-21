<!-- doco:lifecycle v=1 created-at=2026-12-19T13:33:26Z completed-at=2026-12-19T13:59:25Z archived-at=2026-12-21T07:25:31Z -->
# Desktop attachment hover preview

## Purpose
Inspect attached notes, source files and pictures without leaving the conversation or opening each file. Keep the file label close to the pointer as the preview changes shape.

## Scope and acceptance
- Draft and authorized sent cards open one shared preview after 500 ms. Leaving allows 500 ms to reach the panel or another card. Switching within that period is immediate. Preserve existing card actions and inline reference highlighting.
- Show selectable plain text, reading up to 8 KiB initially and another bounded chunk only on downward scrolling near the end. No progress row. Fit pictures without cropping or stretching. Never interpret an untrusted transcript path as a local file.
- Animate opacity and upward entry, reverse on exit, and smoothly move, resize and crossfade on change. Keep metadata on the edge next to the card, including when the panel opens below. Honor reduced motion.
- Offer the same contextual actions on the panel and card, keep the panel during menu use and restrict mutation to drafts. Include original image copy and PNG save with icons; no close-preview command. Support Escape and selected-text copy.
- Update desktop presentation and interaction contracts. No changes to persistence, transport, tool Preview, terminal or web replica.

## Result
Delivered the shared desktop card preview with delayed hover, scroll-driven text reads, selection, fitted pictures, near-edge metadata and attachment menus. Updated both desktop contracts. The locked desktop build, seven focused tests, workspace formatting and Clippy passed (existing warnings outside Desktop). Windows hidden fixture checks verified both card locations, switching, scrolling, clipboard actions, menus and dismissal. The native Save dialog and macOS were not exercised.
