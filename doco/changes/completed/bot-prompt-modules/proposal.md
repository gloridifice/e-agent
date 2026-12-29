<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-29T08:32:53Z completed-at=2026-12-29T08:39:06Z archived-at=- -->
# bot-prompt-modules

## Purpose
Replace conflicting research and delegation defaults with a single decision policy and reduce the number of built-in Workspace Bot prompts.

## Scope and acceptance
Keep fixed identity and product rules, the supplied communication and delegation texts, and the custom instruction slot. Preserve saved overrides without restoring retired defaults. Preview and native delivery must agree, including long UTF-8 prompts split within native limits. Verify scoped editing and Bot-only injection. Do not change ordinary sessions, tool permissions or the storage schema.

## Result
Delivered three built-in prompts, scoped custom instructions and automatic native section splitting. Retired overrides remain editable under Custom.

Verification: `cargo test -p e-server --lib prompts::bot::tests` (2 passed), `cargo test -p e-agent --test codex_native -- workspace-bot` and `cargo check -p e-desktop` passed. The delegation file matched the supplied attachment byte for byte.
