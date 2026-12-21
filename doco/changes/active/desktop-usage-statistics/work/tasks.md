# Tasks

- [x] 1.1 Capture and persist settled usage under the leased transcript owner.
  Acceptance: Final observations persist once; copied history and child work do not inflate totals; overlapping tools do not multiply wall time.
  Verification: Scoped `e-server` transcript and `e-agent-store` branch tests passed. A native Pi loopback case persisted two settled turns, three model calls, 381 tokens and two overlapping reads; SQLite readback kept tool operands and output out of usage call detail.
- [x] 1.2 Query the ledger through the local service and headless Desktop client.
  Dependencies: 1.1
  Acceptance: Reads span saved history independently of transcript loading and are not available to visitors. Pages are bounded and errors remain distinct from empty results.
  Verification: The Windows Desktop read local statistics through the service, before and after both processes restarted. The Desktop and direct visitor composition checks passed; the visitor graph excludes the local catalog. Service reads and scope/cursor failures are separate from the transcript stream.
- [ ] 2.1 Implement native overview, rank, session and execution pages and mock examples.
  Dependencies: 1.2
  Acceptance: Exercise filters, metrics, stacked trends, all-model expansion, multi-term search, round jump and detail views using pointer and keyboard.
- [ ] 3.1 Verify delivery and synchronize current contracts.
  Dependencies: 2.1
  Acceptance: Review native Windows screenshots and isolated persistence after restart, run relevant code and Doco checks, disclose unsupported and unverified scope.
