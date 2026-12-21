# Delivery

- [x] 1.1 Align Cursor model and effort discovery with ACP activation.
  - Acceptance: Check Luna identity and effort handling against native evidence and verify rejection before dispatch for an unavailable route.
  - Verification: Cursor service and unauthenticated checks passed on the adapter branch. On Windows `90741b3e` with installed 2026.12.15-99da7c2, compatibility found 57 matching picker and session entries. The native session confirmed `gpt-6-luna` at `none` and then `medium` without a prompt or new trust.
- [ ] 1.2 Enable DSH catalog discovery and selection.
  - Acceptance: Exercise a multi-model directory, exact route confirmation and native default behavior without creating a conversation at startup.
- [x] 1.3 Qualify Claude Code 2.1.330 discovery and activation.
  - Acceptance: Check custom model selection and context identity, including repeated role mappings, without relaxing tool isolation or dispatching mismatched routes.
  - Verification: On Windows the compatibility check found that `--model` hid the custom default on cold selection. Initializing the native directory before selecting fixed the same-profile switch from `claude-opus-5-5` low back to `deepseek-flash[1m]` high. Both directories had two exact models. The `claude_native` deterministic suite (including refused effort drift) and installed 2.1.330 local gateway run passed. No hosted inference.
- [x] 1.4 Add a model compatibility stage to Desktop acceptance and its guide.
  - Acceptance: Report per-agent CLI version, picker and idle-session differences, effort and route confirmation, failures and missing evidence. Preserve explicit authorization for inference.
  - Verification: All five [desktop plan tests](../../../../../tools/acceptance/desktop-plan.test.mjs) passed with `node --test`. Installed Windows CLIs on the pre-fix product exposed 387 Cursor picker routes versus 57 ACP entries, DSH without a directory and Claude Code 2.1.330 rejected before discovery. Pi confirmed 34 routes and Antigravity 23, including a sampled switch on each. The Codex check exposed 1.5.
- [x] 1.5 Qualify Codex shared model controls without additional guidance.
  - Acceptance: Negotiate the native capability for thread settings independently of additional context. Confirm initial model, effort and a switch with the installed CLI.
  - Verification: Codex 0.178.0 rejected settings updates without the negotiated capability (-32600). The rebuilt acceptance helper confirmed `gpt-6.3-astra` low, then `gpt-6.1-sol` medium on the same idle session without additional context. The first staging command timed out reading the build ID; the staged pair passed `doctor` on recheck.
- [ ] 2.1 Verify integrated desktop selection and synchronize current contracts.
  - Dependencies: 1.1, 1.2, 1.3, 1.4, 1.5
  - Acceptance: Check all three adapters through desktop and scoped service checks, report native limitations and run formatting, lint and Doco checks.
