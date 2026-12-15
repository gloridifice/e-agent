# Claude Code compatibility

## Purpose

Claude Code users cannot use their native agent, account or Anthropic-compatible gateway in a shared e conversation. Text sent to a different backend is not a substitute for native Claude Code.

## Scope and acceptance

Add the `claude` agent to the shared service, terminal and desktop without changing the existing default. Drive the installed Claude Code in a workspace-owned streaming session; retain context across turns, show streamed text and supported tool activity, and support only reviewable one-time permission decisions. Use bounded application history for fresh attachment and qualified handoff. Reuse an existing native authentication setup and inherit its gateway configuration without handling credentials. Keep project trust, managed policy, and execution boundaries native.

### Non-goals

No installer, login/account UI, implicit fallback, native history resume/import, application or native delegation, background shell tools, native MCP or settings management, rich input, steering or effort controls. Detached selection does not start Claude Code or discover models from a live process.

### Acceptance

- Both frontends can select Claude Code, and the real service starts it only on an eligible first send. No prompt, control or credential goes to another backend on failure.
- The supported CLI negotiates the native stream, preserves context across multiple turns through an isolated loopback gateway, streams/finalizes text once, displays tools, fences exact one-time decisions, and interrupts without unsafe replay or uncertain settlement presented as idle.
- Missing CLI/auth and unsupported actions have actionable, non-sensitive errors; native project code/configuration requiring trust is excluded. No credential management, policy overrides, persistence of raw provider frames or new unbounded datastore.
- Process-level IPC, handoff/persistence and frontend route regressions pass; matching IPC and the reserved schema migration retain legacy reads and existing catalog records.
- Genuine authenticated inference is verified separately using an explicitly supplied isolated authorized credential and endpoint. Loopback and fixtures do not satisfy that gate.

## Result

The shared Claude Code backend is implemented for the terminal and desktop. Native CLI 2.1.185 passed the isolated Windows loopback gate for context, streaming, exact model changes, tool consent and interruption. Deterministic service tests passed for fresh and cross-agent handoffs, persistence, refusal, recovery and cleanup. The change remains active: genuine authenticated hosted inference was not run because no isolated test credential and endpoint were explicitly authorized.
