# Tasks

- [x] 1.1 Probe native metadata from Desktop.
  Acceptance: Confirm the idle Claude identity and parse the installed Cursor listing without prompting, login or trust; bound output, lifetime and retries.
- [x] 2.1 Surface registration, refresh and fallback in the model picker.
  Dependencies: 1.1
  Acceptance: Disabled agents disappear; enabled agents remain selectable without metadata, saved models survive failure and retry is available.
- [x] 3.1 Verify the experiment and synchronize the current discovery contracts.
  Dependencies: 2.1
  Acceptance: Scoped checks, a desktop build and isolated native smoke evidence cover the new paths.

Verification: `cargo build --locked -p e-desktop -p e-agent --bin e-server --bin e-desktop` passed. With isolated state and only Claude Code and Cursor enabled, the installed CLIs populated one confirmed idle identity and 382 distinct Cursor IDs. Verified both columns visually. Restarting with invalid launcher paths retained the saved catalogs; fresh state showed native fallback and Retry. A disposable Cursor CLI fixture observed one listing plus three automatic retries, followed by a successful manual retry. No prompt or trust decision was sent.

Verification: `cargo test --locked -p e-server --lib -- cursor_listing_requires only_the_current_registration` passed (2). `cargo test --locked -p e-desktop --bin e-desktop -- shared_history_takeover_and_rejection_without_native_activation picker_can_select_an_enabled_agent_while_its_directory_is_missing desktop_discovery_offers_claude_without_live_metadata picker_defaults_do_not_select_or_close` passed (4). `cargo fmt --all --check` and `git diff --check` passed. Scoped Clippy for e-desktop and e-server passed with warnings.
