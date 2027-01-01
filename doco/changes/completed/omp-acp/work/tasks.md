# Execution tasks

- [x] 1.1 Integrate OMP ACP
  - Design: [implementation](implement.md)
  - Acceptance: Verify models, approvals, stop, MCP and handoff.

- [x] 2.1 Check admission and current contracts
  - Dependencies: 1.1
  - Acceptance: Record client evidence and independent review.

## Verification
### Isolated experiment

Revision `4fa69367`, Windows x64, OMP 19.9.1 ACP v1. Temporary homes, disposable workspaces, synthetic API keys, real native binaries and local OpenAI-compatible loopback inference. No hosted credentials. The service harness uses probe/localtest with thinking off and a separate probe/default-test that must receive zero requests. The Desktop harness uses acceptance/omp-test with thinking off. The TUI smoke test uses ConPTY.

The **release decision is Blocked**. This is a local experiment requiring an explicit executable path. No general selection, LAN launch, managed OMP child, native resume or steering. The table records partial evidence. Each incomplete cell is Blocked for admission even when a particular scenario passed. Untested means no corresponding run. IPC denotes the same verified service path with both frontend prompt contracts.

| ID | TUI | Desktop | Remaining admission evidence |
| --- | --- | --- | --- |
| A01 | Explicit launch, missing opt-in rejected | Picker, lazy attach | Disable during discovery, bad CLI versions |
| A02 | Two live terminal replies | Chat, second turn and reopen | Late events, transport loss |
| A03 | IPC streaming stop and next send | Queue, interrupt and next send | Withdrawal, startup interruption |
| A04 | IPC context after compaction | Pi handoff in both directions, draft restoration | Full guidance and context isolation matrix |
| A05 | IPC deny and permit verified on disk | Read, manual denial, IPC permitted write | Other policy levels and failure paths |
| A06 | IPC idle side answer | Same IPC | Concurrent parent, side worker loss |
| A07 | IPC fresh context with no default inference | Same IPC | Restart and switch after cutoff, failed preparation |
| A08 | IPC help, search and read first user record | Same IPC | Raw field grant, denial and stale grant |
| A09 | Untested | Untested | Orchestration and callback matrix |
| A10 | Host catalog and new attach exclusion tests | Same service | Full capability and isolation matrix |
| A11 | Streaming stop | Streaming stop | Long waits and progress |
| A12 | Segment regression test | Same adapter | Native reasoning and summaries |
| A13 | Real cold start | Real cold start | Controlled delays and budgets |
| A14 | Kernel receipts and binding checks | Same kernel | OMP late, repeated and mismatched events |
| A15 | Sparse Bash, path and MCP unit checks | File read and tool preview | Complete native call and result matrix |
| A16 | Manual one-time decisions | Manual refusal and next turn | Automatic, Full and downgrade matrix |
| A17 | Untested | Tool preview collapse | Multiple shell commands and saved history |
| A18 | Stop and fresh follow-up | Same plus reopen | Process loss, cancellation at other boundaries |
| A19 | Native ACP with real tools | Same protocol | Corruption and unsupported method matrix |
| A20 | Untested | Untested | Same-host baseline and resource comparison |

The clean 4fa69367 Desktop run passed all eight machine checks and visual review of all 33 frames. Evidence is in desktop-qa-8pnrC9 under the Windows temporary directory.

Workspace formatting and Clippy passed with existing warnings. Five adapter tests, five storage catalog checks, five service catalog checks, six kernel behavior tests, six Desktop plan tests, the TUI compaction command test and DSH ACP fixtures passed across the change. The host catalog test was repeated with OMP enabled.

### Review

Initial independent acceptance (s) and audit (m) of `bd1f9d0f` found LAN exposure, whitespace loss, unsolicited namespace inference, permission bookkeeping and projection issues. The follow-up excludes OMP from LAN routes, preserves stream segments and operands, separates side decisions from tool completion, rejects cancellation after native end and disables namespace grouping in a process-local overlay. Dual-model runs verified no unrequested inference at startup or after compaction. Both clients returned the split side answer with its space intact.

The m audit accepted the local opt-in scope at `4fa69367`. The s recheck verified exact whitespace and absence of auxiliary inference, but found a separate remote takeover path. Revision `a2be6bbf` rejects remote takeover of shared OMP sessions, restores local control during a switch and clears reservations for disconnected controllers. The actor regression covers both a live visitor and the same link reconnecting. Shared read-only observation remains available.

Validation on a2be6bbf passed ten service tests with LAN and the OMP opt-in enabled. The rebuilt service also passed both frontend loopback harnesses again.

The final s review of a2be6bbf confirmed that live and reserved remote control are revoked and remote takeover is denied. Both reviewers accepted integration as a local opt-in experiment. General admission remains Blocked as recorded above.
