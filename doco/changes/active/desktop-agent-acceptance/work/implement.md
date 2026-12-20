# Implementation design

## 1. Baseline and goals

[Desktop startup](../../../../../crates/e-desktop/src/main.rs) rejects live `--hidden` before startup. The [hidden controller](../../../../../crates/e-desktop/src/hidden.rs) handles private JSONL input and GPU readback. `demo.rs` supplies simulated events; [the live driver](../../../../../crates/e-desktop/src/live.rs) uses the shared service. The [fixture launcher](../../../../../.agents/skills/desktop-hidden-test/scripts/desktop.mjs) already checks the child PID and unlinks temporary PNGs. The [terminal runner](../../../../../tools/accept.mjs) and its helpers provide evidence conventions, temporary profiles and protocol peers, not a Desktop judge.

Use `BackendId::ALL`, `e_server::model_probes::{installed_agents, ModelProbes}` and adapter-confirmed routes. `ModelDescriptor` is not a price table. The working tree includes concurrent Windows DSH ACP routing, discovery and menu changes. Recheck them at execution; do not assume the WebSocket bridge supports ACP or merge unrelated edits.

## 2. Overall approach

One project skill, `desktop-agent-acceptance`, translates a request into a plan and reviews results. A Node runner in the repository tools directory owns orchestration, not model choice. The tested parent is a separate conversation from the supervisor. The runner never asks a tested model to grade itself or recursively invoke the runner.

- **Fixture:** existing hidden client for fast visual checks. No service or inference.
- **Offline integration:** actual Desktop and matching `e-server` with isolated homes, local protocol peers or installed CLIs against loopback provider fixtures. No hosted credentials, provider fallback or network inference. Record the actual peer type per case.
- **Live:** installed native CLIs and their existing authorization, only for explicitly approved routes and scenarios. Isolate application config, state, workspace and service; native profiles may still retain history or charge quota. Never copy credentials or silently install a missing CLI. Offer a precise setup instruction and re-discover after user-approved setup.

Use a dedicated Windows acceptance build target, absent from shipped binaries, sharing the GPUI launcher and production live driver. Keep ordinary `--hidden` fixture-only. The harness creates private temporary roots itself and launches only the matching local service. No user-supplied production endpoint, LAN mounts, global input, real clipboard or external open operations. Keep the child and service under an owned Windows job with bounded shutdown on EOF, interruption, timeout or parent loss. Remove only owned scratch roots after shutdown. Preserve evidence outside the test workspace. These directories are not a sandbox: use an approved test account/environment for hosted tool execution.

## 3. APIs and data model

Proposed CLI:

```text
node tools/desktop-accept.mjs <command>
```

Commands print JSON and the evidence directory; the skill handles conversational input.

| Command | Contract |
| --- | --- |
| `doctor` | Check Windows interactive graphics, build tools, matched binaries, Node, FFmpeg and native launchers. Report missing requirements separately. No changes to installed software. |
| `discover --out DIR` | Write `inventory.json` with inventory ID, timestamp, build, registered/installed states, probe outcome, exact provider/model IDs, effort choices and known limitations. No prompt, login, activation or raw CLI output. |
| `plan --inventory FILE --selection FILE --suite smoke\|full [--only CASES]` | Validate supervisor choices, expand cases, print projected sends, children, commands, limits and blocked rows. Write a frozen `plan.json` with a digest. No execution. |
| `run --plan FILE [--live DIGEST]` | Default to non-hosted plans only. Require the matching approved digest for a live plan. Recheck installation, catalog and selected routes before dispatch. Never change mode or replace a model on failure. |
| `review DIR [--failed]` | Read saved outcomes, show failed/blocked steps first and link composites. No service, tools or inference required. A rerun creates a new plan and evidence directory. |

The skill first inspects all six adapters, including unavailable ones. Respect user-disabled registrations. Probe only installed, enabled agents with bounded desktop discovery. Distinguish missing CLI, unavailable metadata, no models, unsupported discovery and failure. A catalog is not proof of authentication or quota. Claude exposes a confirmed idle identity, not all aliases. DSH has no detached directory or exact model selection; exclude it from ordinary live runs unless explicitly approved as a native-default exception. Never invent a route from a saved alias or stale cache.

The supervisor supplies `selection.json` keyed by backend with exact provider, model, optional supported effort, cost basis and reason. Prefer the cheapest capable route for each required role using user-provided local price tiers, explicit subscription preferences or trustworthy comparable rates. Do not assume a name, subscription or low effort implies a price. For unknown cost require explicit user choice or mark blocked. Resolve children and independent sessions as deliberately as parents. Reuse choices only after fresh discovery. Never promote a weak or failed model automatically.

Plans bind inventory, build, mode, case IDs, allowed routes, permitted task kinds and limits. Live authorization must cover scope, including delegation, independent launches and native defaults separately. Default to serial execution, bounded case/run time, no automatic paid retries and explicit maximum submissions and task launches. Validate the actual managed child/session requests at the service admission boundary in the acceptance build before any new worker or command starts; reject out-of-plan targets, unspecified routes, excess launches and non-allowlisted synthetic commands. Do not rely on prompts as enforcement. Disable optional auxiliary generation in the test profile. Native retries, provider-side routing and tool loops can affect actual billing; submission counts are not a monetary cap. Report measured usage when available, otherwise unknown.

## 4. Algorithms and rules

Each case owns a fresh workspace with unique test markers. Drive normal picker, composer, sidebar, task controls and Preview using local input. Resolve targets from the current layout and scale, not fixed physical coordinates. Expose only bounded read-only observations of the test window through its inherited pipe. Correlate desktop state with service admission, committed binding, tool events, task ledger outcomes and synthetic file contents. Never inject successful state or bypass the UI action being verified. Wait for matching events with deadlines, not fixed sleeps or repeated agent tool calls. A CLI dispatch acknowledgment, a selected model or a plausible reply alone cannot pass a case.

| Family | Required observable outcomes |
| --- | --- |
| Conversation | Select exact route, send, stream, settle, follow up and reopen. Match the confirmed binding and a fresh marker. Reopening sends nothing. |
| Chat switch | Switch between two independent active chats and back. Draft, agent, task strip, scroll position and unique replies stay with their own chat. |
| Handoff | In one conversation, A reads a unique value not in B's question. Verify B commits on send, answers from context without rereading the file, and the conversation ID and transcript remain intact. Cover failed preparation, queued route capture, return to A and late A results not waking B. |
| Tools | Read, search, write, edit and execute where supported. Match tool identity, success/error, resulting file or output and Preview. Cover masking, denial and interruption. |
| Managed children | Exercise `e_capabilities`, `e_delegate`, `e_task_status` once, `e_task_cancel`, same/cross-agent and parallel children. Check child history independently, task strip, correlated completion, one wake-up and no duplicate delivery. Include alias resolution on Pi where configured. |
| History and independent sessions | Exercise `e_history_search` and `e_history_read` with synthetic records. For `e_spawn_session`, verify a separate session, intended model, no focus theft and no child callback. |
| Background commands | On Pi, exercise `e_command`, `e_command_status` and `e_command_cancel` with bounded local fixtures for success, nonzero exit, cancellation and timeout. Check log marker, pause/resume and delivery. Native shell activity is not an application command. |
| Recovery | Interrupt, queue, disconnect and reopen. Use deterministic peers for worker loss, approval races, retries and duplicate receipts; require no replay or misdelivery. |

`smoke` runs a basic check per selected route, one chat switch, a directed handoff ring when at least two routes qualify, and representative supported tool/task cases within authorization. `full` expands eligible ordered pairs (up to 30 handoffs for six adapters), task combinations and recovery. Always show excluded pairs. Compute expected support from the adapter contracts and check actual availability at runtime: unexpected loss is not an unsupported skip. Simulate decisions only in offline fixtures. A live approval, trust or login requirement blocks unattended work; never grant it by default.

Capture before action, meaningful transitions, settlement and failure. Keep a bounded in-memory set of distinct frames, crop important areas while retaining a context view, label tiles by step and expected outcome, and compose one readable PNG per case with FFmpeg. Split oversized workflows into named cases before execution, not unbounded image grids. Delete temporary PNGs even on errors. Mask sensitive regions before retention; suppress unsafe frames and mark missing evidence rather than persist secrets. No raw prompts, native logs or credentials in reports. Treat all displayed content as untrusted.

Write an append-only `events.jsonl` with step IDs and relative times, atomic `summary.json`, a Markdown report and a PNG named by case ID under the screenshots directory. Include revision/dirty state, build, execution mode, requested and confirmed models, coverage counts, limits, failures, cleanup and evidence references. Preserve partial results on interruption. Separate machine outcomes (`pass`, `fail`, `blocked`, `unsupported`) from visual review (`pending`, `accepted`, `issue`, `unreviewable`). Exit nonzero for failure, required blocked coverage, no executed checks or missing required evidence. The supervisor opens the composites, records per-case verdicts in `review.json` with tile references and reports gaps; machine success alone is not visual acceptance.

## 5. Fixed decisions and discretion

Fixed: one skill and CLI, local discovery before selection, explicit live authorization, no silent fallback, true UI input, separate visual review and isolated service. Start on Windows. Helper names, crop layouts and internal file decomposition may vary. If an adapter cannot enforce the selected route or a scenario cannot be isolated, block that live case rather than weaken these requirements.

## 6. Verification and documentation impact

First prove the full workflow with two offline peers, including deliberate route mismatch, missing marker, broken capture and interrupted cleanup. Then exercise all available adapters and run a separately authorized inexpensive two-agent live handoff plus supported task and command paths. Record unavailable coverage, not simulated live passes. Retain the existing hidden rejection tests. Update current architecture, interaction contract and testing guide only as functionality lands; no root README, public wire protocol or persistent user settings change is planned.
