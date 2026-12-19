# Shared one-shot questions

## Baseline and goals
Baseline: dev/main 6d2df71. The Pi companion also generates titles and checkpoint text: retain that private function, retire its native side-question path. Reuse doco:execution-boundaries, not manual task admission. The shared protocol currently has neither an action nor history representation for BTW.

## Overall approach
The actor owns all mutations. Route a private command to it and broadcast only the visible state, independently of native updates.

## APIs and data model
- Add typed `Action::Btw`, `Update::Btw` and `HistoryFact::Btw` to e-runtime; bump IPC version. Use a distinct exchange with a bounded question and pending/answered/failed/interrupted state. The conversation's durable sequence is its identity. Follow existing controller/binding fences and remote projection rules.
- Use the leased SQLite records order with a separate non-dialogue kind. Exclude it from forward export and branches; the context source admits only dialogue and tool summaries. Persist before publishing, update by conversation and sequence, interrupt orphaned pending rows on actor open, and replay via recent records. Do not synthesize native turns.
## Algorithms and rules
- The e-server actor captures the confirmed live route, cwd and application context through the admission watermark with history/context.rs budgeting and no retrieval tools. Reuse fresh child launch and readiness checks; run at most three independent workers, demand verified ReadOnly, reject interactions and observe the final settled answer. Bound lifetime, shut down before releasing capacity, and keep shutdown accounting separate from main work. No task ledger or callback.
- Both composers reserve the command before ordinary submission. Reuse request rejection draft recovery. Desktop projects a single durable owner with adjacent right/left surfaces and in-place revisions using the existing Markdown and theme renderer. TUI retains the correlated inline style. On paging, do not append a completion for an unloaded row; durable history supplies it.
## Fixed decisions and discretion
Keep restriction verification, separation from delegation and durable ordering mandatory. Module layout and localized wording may vary.

## Verification and documentation impact
- Verify with scoped Rust, isolated service and hidden frontend cases and independent S acceptance against #27. Synchronize architecture, interaction, storage, presentation and runtime documents. No open design decisions.
