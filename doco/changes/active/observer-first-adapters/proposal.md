<!-- doco:lifecycle v=1 created-at=2026-12-30T03:42:24Z completed-at=- archived-at=- -->
# Keep native agents working when e loses observation

## Purpose
A native CLI can still be working when e fails to decode an event, publish a batch or save history. Today those failures can end the dispatch loop, tear down the process tree and cancel managed work. Merely suppressing the error can leave the next message waiting forever for an event e missed.

Make e an observer that sends authorized input. The agent owns execution. An adapter should understand its protocol in depth, but a CLI update should cost the user at most the feature e cannot interpret, not the rest of the conversation.

## Scope and acceptance
- Apply one policy to Pi, Codex, Claude Code, Cursor, Antigravity and DSH, including shared conversations, independent and Bot sessions, and supported managed workers. Isolate healthy children and background commands from parent observation failures. Give Desktop and TUI the same recovery semantics.
- Keep precise native handling first. Default unfamiliar input to bounded generic presentation or a local compatibility warning. Skip damaged records at a known frame boundary, keep draining output and handle the next valid event normally. Never turn unfamiliar input into permission, admission or completion.
- Separate ownership of the process and stdio from observation inside `e-server`. Keep execution, observation health and delivery outcome independent. Recover on the original connection first. Reconcile missing evidence without inventing success, replaying attempted actions or permanently blocking the next safe send.
- Only an explicit stop, a verified safety violation that cannot be contained more narrowly, or three failed recovery attempts after confirmed loss of the live link may terminate ongoing work. Try after 0.5, 2 and 5 seconds, targeting the same work. On exhaustion attempt to stop only the affected owned tree and report whether cleanup was verified. Normal settled retirement and deliberate service shutdown remain separate.
- Replace e-imposed limits on ordinary turn duration and native retry duration with progress notices. Keep bounded resources, startup and operation checks, independent Stop, permission policy, execution boundaries, controller authority and durable delivery safeguards.

Acceptance requires a running agent to survive unknown, malformed, oversized and out-of-order events, slow consumers and local failures. Verify the original process, continued output, working decisions, truthful completion and a subsequent message sent exactly once. Demonstrate recovery on the third attempt, exhaustion with and without cleanup proof, no duplicate writes, unaffected siblings, private diagnostics and working Stop during degradation. Exercise deterministic faults and isolated real CLI workflows; report unsupported recovery capabilities explicitly.

This changes adapter fault handling, session recovery and presentation contracts, not native policy or the meaning of a user stop. No new daemon, survival across `e-server` crashes or upgrades, unbounded buffering, automatic task retry or substitution of a fresh session for a live reconnect. A saved session ID alone cannot recover a running turn.

## Result
Pending — not completed.
