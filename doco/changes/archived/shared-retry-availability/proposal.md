<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=2026-12-13T11:12:14Z archived-at=2026-12-21T07:29:37Z -->
# Hide unsupported application retry in shared sessions

## Purpose
The Behavior switch promises five retries even though shared Pi starts with application recovery disabled.

## Scope and acceptance
- Do not present a mutable retry switch or enabled-recovery tip in the shared frontend. Preserve the stored setting and any supported non-shared consumer. Native retries remain untouched.
- Keep settings cursor, rendering and editing aligned after filtering. Check the real settings path and relevant tests. Reconcile configuration documentation with the shared IPC availability contract.
- No new scheduling or retry IPC: enabling extra model calls is not part of this fix.

## Result
Both the /settings command and the settings shortcut now use the same visible rows for navigation, editing and rendering. Shared sessions hide Pi fallback retry and exclude tips that require it, without changing the saved preference or native retries. Non-shared Pi retains the control. The config contract and embedded example now distinguish storage from availability.

Verification: reproduced both settings and tip regressions before the fix. `cargo test -p e-tui --lib -- settings tips:: config::tests input_page::tests key_mapping_global_pages key_mapping_page_browse key_mapping_reload` passed all 53 selected tests, including the rendered settings paths, config round-trip and tip rotation. `cargo test -p e-server --test architecture` and `cargo fmt --all --check` passed. A wider controller run found an unrelated “/side new” draft assertion failure, also reproduced on `e327707`.
