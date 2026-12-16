# Tasks

- [x] 1.1 Observe typed parent and child commands, reconcile and persist ownership.
  Acceptance: Verified changes survive reopen; unrelated or failed operations do not claim trees.
- [x] 1.2 Integrate delegation and advisory Git checks.
  Acceptance: Temporary use, adoption, settlement and local directory fallback preserve existing guards.
- [x] 2.1 Deliver counts and branch labels to clients and render the desktop tree.
  Dependencies: 1.1, 1.2
  Acceptance: Live and recovered rows agree, hover actions remain available, no command or settled child nodes.
- [ ] 3.1 Synchronize current contracts and verify delivery.
  Dependencies: 2.1
  Acceptance: Scoped tests, formatting, Clippy, Doco checks and independent acceptance review.

Verification: `cargo test -p e-server --lib storage::` passed (18), including Git-backed ownership, delegated provenance, movement, removal, pruning, reopen and unavailable metadata. `cargo test -p e-runtime --lib session_client::tests` passed (7), `cargo test -p e-agent --bin e shared_frontend::workspace` passed (2), and desktop `sidebar_reveals` and `live::tests::session_trace_v1` passed. `cargo fmt --all --check` and `git diff --check` passed. Workspace Clippy completed with warnings. The s-model review identified six issues. Changes after review reject ambiguous compound commands, preserve ownership across consecutive moves by Git registration, re-discover a late-initialized parent, drain accepted updates on shutdown, refresh disconnected desktop counts without overwriting active rows, and show the basename for detached children. The expanded ownership test failed before correction. Updated real-Git and desktop tests passed, as did `cargo clippy --workspace --all-targets` (warnings), formatting and diff checks. `cargo test -p e-agent --test codex_native -- <mode>` passed for `shared-children`, `background` and `idle-shutdown` after restoring the missing-project diagnostic for a name-only selector. The second s-model review found quoted variable expansion, first observation after rapid moves or registration reuse, and late Git identity loss on list failure. All three real-Git cases failed before correction and passed afterwards. The final `storage::` run passed 19 tests; the three native modes, workspace Clippy (warnings), formatting and diff checks passed again. Independent re-acceptance pending.
