<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-21T08:03:39Z completed-at=2026-12-21T08:21:24Z archived-at=- -->
# desktop-hidden-projects

## Purpose
Desktop can hide local projects, but its existing restore menu does not offer a searchable history, hide order, or a way to delete a hidden project's history.

## Scope and acceptance
- Reveal the Projects heading's device, usage and project history buttons only while the pointer is over the sidebar. Keep Add project visible and in the same place. Moving from the sidebar into a history panel must not close it.
- Reuse the conversation history panel for hidden local projects: newest hide first, the same date groups, search by name or path, unhide on the left and confirmed deletion on the right. Store hide times alongside existing hidden project preferences; older entries without a timestamp belong under Older.
- Restore a project without opening a tab. The delete action uses the existing exact-directory e history deletion and its safeguards; it does not delete project files, native histories, remote mounts or unrelated project history. Keep the panel open after either action. Verify both history scopes, hover and destructive confirmation in a native fixture.

## Result
Delivered a shared history panel for projects and conversations and hover-only secondary actions in the Projects heading. Existing Hidden projects menu entries open the same panel. Project deletion continues to use the existing offline exact-directory maintenance operation.

## Verification

## Verification

A hidden native Windows fixture at 1500 × 1000 showed only Add project at rest and the other heading buttons on hover over blank sidebar space. Moving into the panel kept it open. A newly hidden project stayed first after restart. Path search included legacy undated rows under Older; Unhide restored a row without opening a tab. Enter cancelled the deletion confirmation by default; confirmed deletion kept the panel open and removed only the chosen project from the fixture. Its directory and example file remained. The separate conversation history showed only conversations in the selected project. The native build, scoped Clippy and all three storage deletion tests passed.
