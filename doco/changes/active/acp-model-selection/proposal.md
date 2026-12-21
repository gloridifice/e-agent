<!-- doco:lifecycle v=1 created-at=2026-12-21T10:12:48Z completed-at=- archived-at=- -->
# Select Cursor, DSH and Claude Code models in Desktop

## Purpose
Desktop offers Cursor CLI aliases that fail the first ACP send, and hides DSH models behind a single native default. Claude Code 2.1.330 is rejected before discovery despite exposing custom models in the CLI. A user should be able to choose a supported model before sending without accidentally using a different reasoning level.

## Scope and acceptance
Use native metadata for discovery and ACP for Cursor and DSH session confirmation. Qualify Claude Code 2.1.330 through its native stream-json controls, including selectable custom models and safe activation. Replace incompatible discovery and default-only assumptions. Show reasoning separately when the adapter can apply it independently. Exercise GPT-6 Luna and a multi-model DSH catalog, including refusal of an unavailable selection before dispatch. Add a documented prompt-free compatibility check comparing desktop selection with native idle sessions for each enabled agent. Distinguish failures, blocked evidence and disabled agents from successful checks. Keep native defaults usable, require reselection for unresolvable legacy identities and preserve workspace trust and lazy session startup. Do not add provider credentials, change hosted entitlements or duplicate native catalogs in the UI.

## Result
Pending — not completed.
