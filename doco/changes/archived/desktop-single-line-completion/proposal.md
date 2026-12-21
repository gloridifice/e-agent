<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-17T04:42:54Z completed-at=2026-12-17T04:50:36Z archived-at=2026-12-21T07:27:07Z -->
# Compact desktop command suggestions

## Purpose
Two text lines per command take too much vertical space above the composer, especially at high zoom.

## Scope and acceptance
Use one compact row for each command, skill and argument. Keep the name prominent, show its description inline, retain the source label and reveal full text on hover. Long text must truncate within its row, including in a narrow window. Preserve the file list, matching, keyboard navigation and click targets. Update the desktop style guide and verify the result in a desktop fixture and focused interaction tests.

## Result
Commands, skills and arguments now use the same compact row height as files. Descriptions sit beside names, aliases stay together and the trailing source remains visible. Longer descriptions truncate and can be read on hover. The desktop style guide describes this layout.

Verification: 45 completion and shortcut tests passed. In an isolated Windows fixture at 1120×780 and 780×630, command and skill rows stayed on one line, including at 200% zoom. Checked the full description tooltip, the grouped close aliases, scrolling to the last skill and Tab followed by Enter to insert a compaction model.
