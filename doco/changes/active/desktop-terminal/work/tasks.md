# Execution tasks

- [x] 1.1 Add shell preferences and local PTY lifecycle
  - Acceptance: Shell choice survives restart, launch uses the supplied directory, busy detection and cleanup work.
- [x] 1.2 Integrate terminal tabs, native grid and key routing
  - Acceptance: Splits and reuse follow the focused dock, navigation and effective bindings win, other input reaches the PTY; terminal tabs stay ephemeral.
- [x] 2.1 Verify delivery and synchronize current documents
  - Dependencies: 1.1, 1.2
  - Acceptance: Exercise desktop, layout and input behavior, check formatting and lint, document supported behavior and limitations.

## Verification
- `cargo test --locked -p e-desktop` passed 52 tests, including the 999/1000 split, folded dock reuse, effective Alt binding and PTY byte delivery, clipboard, interrupt, and mixed-separator CMD launch. `cargo test --locked -p e-frontend` passed 2 tests.
- `cargo build --locked -p e-desktop`, `cargo fmt --all --check`, `cargo clippy --locked --all-targets` and `cargo clippy --locked --all-targets -p e-desktop -p e-frontend` passed. Existing warnings remain in other packages.
- Isolated Windows `--mock` fixture with temporary function-key bindings: verified right and bottom splits, terminal reuse, PowerShell and CMD input/output, settings page, restored CMD preference, busy confirmation with Cancel selected, idle close, cleanup on exit and persisted layout without terminal tabs. Separate PTY smoke exercised cwd, interactive execution, resize request, process detection, exit and close with a child.
- Limits: Windows checks shell children, not commands executing within the shell itself. Git Bash, WSL, custom executables and non-Windows platforms were not manually exercised.
