# Execution tasks

- [x] 1.1 Repair approval validation, refusal diagnostics and withdrawal.
  - Design: [implementation](implement.md)
  - Acceptance: Declines are explained, stale grants cannot be sent and observers clear resolved reviews.
- [x] 1.2 Repair transcripts, output accounting, model evidence and collaboration fences.
  - Acceptance: One echo, accurate targets and terminal outcomes, no silent truncation or stale confirmation.
- [x] 2.1 Validate affected contracts and obtain acceptance review.
  - Dependencies: 1.1, 1.2
  - Acceptance: Scoped checks and review cover the reported regressions, with limitations and any contract updates recorded.

## Verification
- `cargo test --offline --locked -p e-agent --test antigravity_native --test claude_native --test codex_native --test cursor_native --test pi_shared --no-fail-fast` passed with isolated peers after review. A preliminary run also passed without default features. A separate Cursor run hit the workspace-trust process-exit assertion once; the unchanged check passed on rerun.
- Coverage includes correlated live echo and cold history, incomplete and repeated-body reviews, terminal withdrawal, stale decisions, observer withdrawal, revised Claude text, Cursor UTF-8 segmentation and handoff, and Codex moves and collaboration evidence. The long-response handoff exposed an input limit shared with the output segment size; the two budgets are now independent and the fixture checks the tail after reattachment.
- Independent static review (GPT-6.2 Sol) requested corrections before merge. Follow-up regression checks verified strict approval target comparisons, replay without retired parent or child approval bodies, ordinary Cursor text split at a diagnostic-like boundary, and rejection of a bare model fallback. History shows saved failure/interruption classes; the existing durable format does not identify individual model limits. Codex move summaries and previews now show direction.
- Scoped `e-server` tests (`tool_contract`, `combined_route_needs`, `eligibility`, `subscriptions::`, `history_tests::`), desktop transcript tests, TUI tool/lifecycle/localization tests and runtime session-client tests passed (45 tests). `cargo fmt --all --check`, `git diff --check` and `cargo clippy --workspace --all-targets --locked --offline` passed; existing Clippy warnings remain.
- No live cloud prompts, native consent actions or GUI automation. Original Antigravity permission frames were not available. Codex route drift, intentional empty aggregates and Cursor diagnostic boundaries are guarded conservatively; actual client behavior remains version-dependent. Text indistinguishable from a dedicated native diagnostic still fails closed.
