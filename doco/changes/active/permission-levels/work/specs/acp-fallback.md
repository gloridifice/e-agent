# ACP one-time permissions and recovery

## Scope and current contracts
Clarify [interactive launch permissions](../../../../../specs/runtime-and-adapters.md#interactive-launch-permissions). The service must keep normal conversations moving rather than treating optional presentation details as authorization requirements.

## Requirements
- An identified, live, owned native tool request with an unambiguous one-time option is the authority in Full. Prefer its supplied values over earlier operands. Never require matching past arguments, a fabricated working directory or optional line information. Normal Full requests must not require controller input.
- Automatic and Manual compare overlapping operation evidence. Changed commands, cwd, path lists, search arguments or native Cursor read targets are conflicts. An absent optional line, missing earlier arguments, a sparse update or a newly supplied cwd is not itself a conflict. Retain prior compatible details where required to display the operation. Do not infer an absent cwd. Only exact eligible requests can use Automatic's local fallback.
- Initial terminal tool observations and later terminal updates both close ownership. Never reopen them by accepting a subsequent permission callback. Reject foreign, stale, cancelled, duplicate or ambiguous grants without applying them to another request. Questions, login, trust and persistent choices do not become automatic one-time approvals.

## Boundaries, errors and compatibility
Missing optional evidence falls back to the valid native request or a bounded truthful review. Unknown but reviewable tools remain controller-owned. If no safe response or review exists, decline just that callback, explain it without leaking operands and allow the native agent to continue. Do not replay the prompt, suppress genuine transport uncertainty, or convert denial into a successful operation. No extra policy toggles or command heuristics.

## Acceptance scenarios
1. Windows DSH ACP: initial completed, failed or cancelled and the corresponding terminal updates never grant the same tool ID; no stale pending decision and no bogus unresolved tool. A subsequent valid operation can proceed.
2. DSH live execute with no announced input and a complete current command/cwd: Full selects allow_once. A matching command with newly supplied cwd in Manual is reviewable. An ID-only callback still works with a valid announcement.
3. Antigravity same path with optional line omitted is reviewable in Automatic and Manual. Multi-file and genuine supplied-operand differences follow the level matrix. Cursor retains the corresponding title-path behavior.
4. Pass the [72-case IPC matrix](#72-case-ipc-matrix) and rerun the native Pi and parent/child handoff workflows. Verify at least one refusal followed by useful work on the same live conversation. No approval for terminal or persistent-only requests.

## 72-case IPC matrix
Run each of the 12 cases per backend at all three levels through the real service with isolated ACP peers. Require 72/72. Allow means selecting the unique one-time grant without a prompt. Review means the current controller must approve before selection. Cancel means no grant and no pending review.

| Backend | Cases | Full | Automatic | Manual |
|---|---|---|---|---|
| Both | `persistent-only`, `ambiguous-once`, `auth-consent` | Cancel | Cancel | Cancel |
| DSH | `initial-completed`, `initial-failed`, `initial-cancelled`, `later-completed` | Cancel | Cancel | Cancel |
| DSH | `missing-initial-input`, `later-cwd`, `missing-cwd` | Allow | Review | Review |
| DSH | `id-only` | Allow | Allow | Review |
| DSH | `changed-command` | Allow | Cancel | Cancel |
| Antigravity | `terminal-reuse` | Cancel | Cancel | Cancel |
| Antigravity | `omit-line`, `missing-cwd` | Allow | Review | Review |
| Antigravity | `later-cwd` | Allow | Allow | Review |
| Antigravity | `changed-line`, `changed-path`, `changed-multi-path`, `changed-query`, `changed-command` | Allow | Cancel | Cancel |

The execute cases use `pwd` with an explicit cwd unless the case omits or delays it; `changed-command` substitutes `whoami`. The ID-only callback follows a complete announcement. Check that reviews display a later cwd and never invent a missing one. `omit-line` keeps the original path.

## Current-document impact
Preserve the existing level and identity contracts. Clarify sparse updates and terminal ownership in current runtime documentation if needed.
