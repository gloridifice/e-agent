<!-- doco:lifecycle v=1 created-at=2026-12-29T05:59:21Z completed-at=- archived-at=- -->
# desktop-settings-page

## Purpose
Desktop settings have outgrown the small dialog. Bring the reviewed web layout to native Desktop for [#34](https://github.com/gloridifice/e-agent/issues/34) and retain the standalone browser reference.

## Scope and acceptance
Keep the original centered desktop dialog size with fixed category navigation, search and a scrolling page. Move the paste threshold to General and thumbnails to Appearance → Attachments. Keep the familiar native controls, including separate shortcut and prompt drafts. Preview theme, fonts, activity and attachment changes inline. Keep inset hover targets within groups and the parent control reachable when collapsed. Extend the native settings layout to Connect, Share this PC and Devices. Expanding a group must not toggle sharing or change project access. Verify English and Chinese, normal and reduced space, keyboard navigation and dismissal in a hidden native fixture. No new preferences, service changes, WebView, release or upstream dependency publication.

## Result
Desktop now has a searchable settings dialog with inline previews and inset hover targets. The dialog retains the original desktop dimensions and outside-click dismissal. The LAN dialog uses the same card hierarchy. Collapsing sharing settings preserves edits and leaves sharing and project access unchanged. The standalone website reference ships alongside the homepage. Reusable layout components live in e-native-ui on the pinned GPUI dependency; editing and persistence remain in Desktop. Edge and the hidden Windows fixture verified both target sizes, including disabled and collapsed groups. No service or storage changes were needed.
