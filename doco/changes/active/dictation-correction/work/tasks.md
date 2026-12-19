# Execution tasks

- [x] 1.1 Share typed context selection below handoff and expose local read-only dialogue selection.
  - Design: [selection](implement.md#4-algorithms-and-rules)
  - Acceptance: Mixed histories respect kind, interval, turn and message limits, current finalized messages, chronological order, Unicode budget and conversation boundaries. Tools and summaries cannot enter dialogue. Existing handoff and checkpoint behavior is unchanged.
- [x] 1.2 Introduce the Desktop corrector interface, direct DeepSeek adapter and Voice settings.
  - Design: [provider and preferences](implement.md#3-apis-and-data-model)
  - Acceptance: Explicit opt-in, secure key sources, context disclosure and connection check work without agent registration. Old preferences do not enable export. Verify request separation, output validation, safe errors and bounded failure.
- [x] 2.1 Replace the agent refinement route with guarded correction before insertion.
  - Dependencies: 1.1, 1.2
  - Acceptance: All recognizers use the same final-text path. Success and failure insert once, cancellation and stale results never write. No agent refinement traffic remains; titles, unrelated request correlation, fixtures and remote isolation still work.
- [ ] 3.1 Verify the delivered workflow and synchronize current contracts.
  - Dependencies: 2.1
  - Acceptance: Exercise hidden Desktop settings and editor interactions, including timeout, cancellation, changed drafts and chat switches. Verify actual DeepSeek correction with synthetic dialogue, no live agent and no secret disclosure. Record scoped regression checks, formatting, Clippy and Doco validation; document any outstanding platform limits. Update the affected current contracts listed in [verification](implement.md#6-verification-and-documentation-impact).

## Verification

- `cargo test --locked -p e-server --lib storage::context::tests` passed both cases, including selection under a live lease, mixed kinds and bindings, active and complete turns, original text before the checkpoint, Unicode budget, bounds and isolation. Desktop’s live driver read saved dialogue before attaching in `shared_history_takeover_and_rejection_without_native_activation`.
- `cargo test --locked -p e-agent --no-default-features --test pi_shared -- checkpoints` passed Pi summary reuse, Codex cutoff, budgeted cold handoff and approved history access. The DSH test `dsh_shares_one_native_dispatch_without_claiming_settlement` passed and observed the isolated title request. The `e-runtime` `session_client::tests` suite and Desktop’s `native_commands_use_the_advertising_pi_binding_and_acknowledge_only_on_reply` case passed.
- `cargo test --locked -p e-desktop --bin e-desktop correction::tests` passed the legacy default-off and loopback wire cases. The loopback peer checked separated fields and omitted references, and sent refused, incomplete, malformed, oversized and redirect responses. `voice::tests` passed the unchanged cloud transcription wire case. The opt-in `correction::credentials::native::windows_vault_synthetic_round_trip` passed save, read and removal on a disposable Windows credential entry; it did not read the product entry.
- Hidden Windows Desktop: used the project launcher and the [correction fixture](../../../../../crates/e-desktop/fixtures/dictation-correction.json) at 1800 × 1300 physical pixels (scale 2) in isolated layouts. Verified old `refine: true` still produces raw text, the new opt-in and context toggle save independently, optional rules persist, and the synthetic connection check completes. Verified progress with no provisional insertion, one corrected replacement of a selected span, raw fallback and a notice on failure and at the five-second deadline, and blocked Send by keyboard and pointer while waiting. Escape, the Cancel control, draft and selection changes, focus loss and a chat switch discarded pending corrections. Each hidden status retained the child PID and hidden state. Screenshots and replays were inspected in the worktree’s ignored acceptance output. The fixtures used no recognizer, listening service, provider or credential store.
- `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets` (existing warnings), `git diff --check`, and `doco check dictation-correction` passed. Current architecture, runtime, interaction, presentation and storage contracts were updated. macOS Keychain, physical microphone permission and native IME delivery were not exercised on this Windows workstation.

Direct DeepSeek acceptance remains pending: the test process had no authorized `DEEPSEEK_API_KEY`. Inject an authorized temporary key through the environment and run the real adapter using synthetic input only:

```powershell
cargo test --locked -p e-desktop --bin e-desktop correction::tests::deepseek_live_synthetic -- --ignored --exact
```
