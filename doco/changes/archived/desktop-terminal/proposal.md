<!-- doco:lifecycle v=1 created-at=2026-12-15T03:51:33Z completed-at=2026-12-21T07:24:53Z archived-at=2026-12-21T07:27:10Z -->
# Desktop terminal tabs

## Purpose
Run interactive commands beside a conversation without leaving the desktop or sending local input and output to an agent.

## Scope and acceptance
- Open an independent terminal tab with configurable Ctrl+T in an existing terminal dock or a new split beside/below the focused dock. Focus immediately, support ordinary tab movement and Alt navigation, preserve running shells across tab switches.
- Use a real PTY and a native, themed, selectable terminal grid. Effective, applicable desktop shortcuts take precedence; otherwise route input to the shell. Support clipboard operations and interrupt.
- Persist the default shell and custom arguments. Start in the source workspace, confirm closing busy terminals and release processes on close or exit. Do not restore terminal tabs or save their output; no server or standalone TUI changes.

## Result
Delivered local PTY-backed terminal panels with shell preferences, shared key mapping and native split and tab handling. The build and 52 Desktop tests passed. An isolated Windows fixture and PTY smoke test verified PowerShell and CMD input and output, panel reuse, resize, busy close confirmation and shutdown. Git Bash, WSL, custom executables and non-Windows runs were not manually exercised.
