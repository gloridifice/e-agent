<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T11:09:28Z completed-at=2026-12-13T11:12:28Z archived-at=2026-12-21T07:27:59Z -->
# Preserve shared routing when Enter accepts a macro suggestion

## Purpose
Typing an exact macro ID opens the suggestion list. Enter then resolves to Accept rather than Send and skips shared Record capture, so the expanded text goes to the baseline model instead of the selected override.

## Scope and acceptance
- Route a committed suggestion through the same shared submission handling as an ordinary send. Keep non-committing completions, local macros and search unchanged.
- Verify typing an exact macro in the real Pi terminal sends the body to the override and the next prompt to the baseline. Retain the original invocation until acknowledgment. Run focused key mapping checks.
- Preserve the composer on an unavailable local side-session action, including a macro targeting that command. Restore existing behavior without changing key bindings, IPC or saved configuration.

## Result
The shared frontend now captures commits from the suggestion list before input is cleared. Unsupported side sessions also leave the draft intact.

Verification: In a real PTY with native Pi, the second request previously used the baseline and now selects the temporary model; the third request uses the baseline again. `cargo test --locked -p e-tui --lib key_mapping` passed all 30 cases including typed macro dispatch and unavailable commands.
