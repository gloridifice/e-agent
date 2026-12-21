# Tasks

- [x] 1.1 Capture and persist settled usage under the leased transcript owner.
  Acceptance: Final observations persist once; copied history and child work do not inflate totals; overlapping tools do not multiply wall time.
  Verification: Scoped `e-server` transcript and `e-agent-store` branch tests passed. A native Pi loopback case persisted two settled turns, three model calls, 381 tokens and two overlapping reads; SQLite readback kept tool operands and output out of usage call detail.
- [x] 1.2 Query the ledger through the local service and headless Desktop client.
  Dependencies: 1.1
  Acceptance: Reads span saved history independently of transcript loading and are not available to visitors. Pages are bounded and errors remain distinct from empty results.
  Verification: The Windows Desktop read local statistics through the service, before and after both processes restarted. The Desktop and direct visitor composition checks passed; the visitor graph excludes the local catalog. Service reads and scope/cursor failures are separate from the transcript stream.
- [x] 2.1 Implement native overview, rank, session and execution pages and mock examples.
  Dependencies: 1.2
  Acceptance: Exercise filters, metrics, stacked trends, all-model expansion, multi-term search, round jump and detail views using pointer and keyboard.
  Verification: Reviewed Windows hidden `--mock` screenshots at 1500×1000 and 950×690. Exercised the menu, sidebar and conversation entries; all date ranges, metric switches, project/model filters, chart hover and six model series; sorting, scrolling, multi-term search, clearing and keyboard selection; token breakdown, round jump, parallel lanes, and model and tool analysis. Rebuilt and verified both pointer and Escape clearing after finding a stale-query defect.
- [x] 3.1 Verify delivery and synchronize current contracts.
  Dependencies: 2.1
  Acceptance: Review native Windows screenshots and isolated persistence after restart, run relevant code and Doco checks, disclose unsupported and unverified scope.
  Verification: Windows regular Desktop/service and acceptance builds passed. Reviewed hidden mock and native Pi screenshots and verified ledger equality after Desktop and service restart without a second send. Scoped Rust tests, workspace formatting and all-targets Clippy, Desktop/direct visitor graph checks and Doco checks passed. Clippy retained unrelated workspace warnings. Hosted providers, non-Pi adapter execution, macOS visuals and live LAN were not qualified.
