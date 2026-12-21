<!-- doco:lifecycle v=1 created-at=2026-12-17T03:47:53Z completed-at=2026-12-17T04:41:48Z archived-at=2026-12-21T07:25:40Z -->
# Desktop composer completion

## Purpose
The desktop composer can send an unmatched query or interrupt work while its hints still offer completion. A menu backdrop intercepts editing clicks. Commands, skills and paths are hard to distinguish, and a cold recursive scan can delay a newer query.

## Scope and acceptance
- Keep editing directly available through a nonmodal, caret-anchored surface. Show search progress, no matches and path failures. Keep keyboard selection visible and stable across refinements and catalog refreshes. Retained results must never accept a stale edit.
- While completion is open, plain Enter and Tab only complete a current candidate. Escape closes the layer without changing the draft or interrupting work. Preserve composition, selection, repeat protection, explicit send, newline and unrelated application shortcuts.
- Group and identify desktop actions, native commands, extensions and skills. Collapse equivalent quit aliases while retaining lookup and dispatch. Search names and descriptions with visible matches. Support leading whitespace, explicit skill forms and Pi compaction subcommands and model arguments.
- Offer folders at the root, direct directory browsing and ranked project file lookup, including Chinese prose boundaries. Distinguish filenames from their parents, provide full paths on hover and preserve quoted source, atomic labels and the text after the caret.
- Reuse bounded project and folder search data, narrow prior matches, stop obsolete work and disclose incomplete results. Preserve ignore rules and workspace confinement.
- Verify the desktop interaction and presentation contracts with scoped Rust and fixture checks. Leave the terminal, public command semantics, transport, storage and ordinary menu behavior unchanged.

## Result
Desktop completion now follows the active query without blocking the editor. It shows search and error states, protects drafts and running work from unintended Enter or Escape actions, and preserves selection across valid refreshes. Commands and skills have searchable descriptions, grouped sources, a single close entry and guided compaction arguments. File completion offers directory browsing, ranked project search, Chinese input boundaries and short labels with full paths on hover.

The desktop tests and isolated Windows interaction checks passed. A 55,000-file fixture verified lookup beyond the old scan limit, safe input during a cold search and narrowing to a single file. The desktop interaction, presentation and style documents reflect the delivered behavior.
