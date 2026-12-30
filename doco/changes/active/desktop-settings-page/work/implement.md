# Implementation design

## 1. Baseline and goals
The original [settings overlay](../../../../../crates/e-desktop/src/ui/menus/settings.rs) renders a centered nine-page dialog. The standalone website prototype exercises the new hierarchy. Keep real editor state and callbacks in Desktop.

## 2. Overall approach
Use a reusable GPUI settings surface in `e-native-ui` built against the pinned `yummy-gpui` Kit. The container owns spacing, including the gutter outside child hover targets. The host supplies translated navigation items, content and action handlers. Keep the standalone web entry independent of the homepage. The full-window browser reference does not define the desktop dialog dimensions.

## 3. APIs and data model
Desktop supplies the same responsive dimensions as other sidebar dialogs. Settings uses a retained filter input with transient disclosures. Keep the existing menu selection mechanism and page identities for shortcuts and voice. Replace the Input slot with Attachments. Search links to pages or a filtered shortcut editor. No change to command routing, IO, application configuration or persistence formats.

## 4. Algorithms and rules
Use the normal page selection path for navigation and search, including lazy prompt reads. Clear search before dismissal. Do not interpret editing keys as page navigation. Never clear a child setting on collapse or dependency changes. Share one inset policy across groups and adapt to narrow windows. Use bundled assets and synthetic text for previews, never conversation contents.

## 5. Fixed decisions and discretion
Do not install a web runtime or transplant simulated backend behavior. Keep reusable primitives free of e commands and storage. A separate upstream publication is outside this change.

## 6. Verification and documentation impact
Build the web entries and Desktop. Exercise the hidden Windows fixture at desktop and smaller sizes with mouse and keyboard. Check prompt confirmation, attachment switches, page search and native previews. Update the current interaction contract and development guide. No service or storage migration.
