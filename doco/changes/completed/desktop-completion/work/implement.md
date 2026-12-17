# Implementation design

## 1. Baseline and goals
At ffbe0ca, e-desktop's ui/completion.rs creates a session for every query, suppresses empty popups and delegates to OptionsPopup. ui/menus/keyboard.rs can then route the same key differently from ui/hints.rs. ui/completion/paths.rs scans a single short-lived scope without cancellation. ui/commands.rs and port.rs already own local dispatch and the Pi directory. The parallel hidden fixture work in the main checkout is outside this worktree and is only relevant for validation.

## 2. Overall approach
Keep edits, focus and acceptance in the desktop composer. Feed the same active state to hints, the key router and a dedicated, virtualized GPUI list using the existing theme and SlidingHighlights. The pinned ordinary menu keeps its normal backdrop. Use measured input geometry, viewport clamping, scrolling, outside mouse observation without interception, and disabled retained rows during refresh. Do no filesystem work in rendering.

## 3. APIs and data model
Query::parse uses source byte offsets. Typed suggestions distinguish local, Pi, extension, skill, argument, directory and file data. Derive labels and highlights separately from submitted values. Keep identity across valid refinements by the selected value and kind, and fence asynchronous results and clicks by generation, editor, conversation, cwd and current query. Invalidate on dismissal, focus loss and replacement. Keep path caches in the existing background worker, with latest-only bounded channels and cancellation visible during scans and filtering. Do not persist completion data.

## 4. Algorithms and rules
- Reserve plain navigation, accept and dismiss keys for the open layer, including empty and failure states. Ignore held acceptance and dismissal. Preserve IME, decision and focus priority. Allow explicit modified actions through the binding registry.
- Rank exact, prefix, substring, subsequence and description matches. Keep groups contiguous, put the best match first and treat aliases as alternate search names. Only a real skill request selects the skill namespace. Use the attached Pi directory and known Pi routes for compact arguments. Keep free instructions and bare compaction usable.
- Parse @ after whitespace, Chinese text or suitable punctuation without hijacking email addresses. Browse root entries immediately and filter one level after a separator. Search project files by basename then path. Reuse normalized entries and filter a complete previous match set before limiting display. Bound cache memory and freshness. Reject unsafe relative paths, Git metadata and directory escapes, skip unsafe token characters and distinguish missing, unreadable and partial scopes.
- Revalidate before changing the draft. Insert canonical source with separators and quotes, place the caret inside unfinished quoted directories and preserve following text. Keep files and skills atomic. Use full path text for inspection.

## 5. Fixed decisions and discretion
Use existing GPUI APIs and the existing ignore walker. Keep live authorization and submission rules unchanged. Presentation metrics, private helpers and cache budgets may be tuned against fixture results. No blocking decisions.

## 6. Verification and documentation impact
Cover query edits, ranking, ignores, cancellation, index reuse and stale results. Exercise real key dispatch, selection and pointer behavior with an isolated desktop fixture. Verify formatting and lint for Rust changes. Update the desktop interaction and presentation specs and style guidance for the dedicated surface. Shared component ownership and the external service contract remain unchanged.
