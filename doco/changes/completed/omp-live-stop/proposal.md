<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2027-01-02T05:02:35Z completed-at=2027-01-02T05:12:15Z archived-at=- -->
# omp-live-stop

## Purpose
OMP can ask for manual approval under Full access when a native tool has no typed operation. A normal Stop also closes the ACP worker and loses native history on the next send.

## Scope and acceptance
Use the service permission broker for every valid one-time OMP tool callback, including opaque tools and MCP. Preserve manual decisions, live downgrades and rejection of uncorrelated or non-tool requests. Keep the live OMP binding after a correlated Stop and terminal prompt response. Do not change DSH teardown, force end, cold reopening or durable resume.

Exercise the installed CLI with isolated inference. Check automatic and manual tool decisions, streaming cancellation and a follow-up on the same native history without a second handoff.

## Result
Full access now handles correlated OMP native and namespace callbacks through the live service policy. A confirmed Stop settles the prompt on its existing worker and withdraws outstanding reviews. Cold startup and DSH cancellation are unchanged.

## Verification

On Windows with OMP 19.9.2 and isolated loopback inference, both `omp-loopback.mjs` frontend scenarios verified MCP history, eval, automatic writes, manual denial and approval, Stop during streaming and pending review, and the original partial reply and tool result in subsequent model requests. Five adapter tests and four service permission tests passed. Desktop `tools-omp`, `approval-omp` and `interrupt-omp` passed machine checks and visual review.
