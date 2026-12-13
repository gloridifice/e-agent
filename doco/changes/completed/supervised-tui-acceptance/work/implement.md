# Implementation design

## 1. Baseline and goals
At d106e5e tools/record-demo.mjs assumes user authentication and tui-test. The Rust native harnesses exercise protocols, not terminal input. Keep those as focused checks. No system tui-test binary is assumed.

## 2. Overall approach
Create a repository-owned Node runner under tools using pinned node-pty and @xterm/headless or equivalent for real terminals. Keep PTY operations, backend sandbox setup and scenario assertions separate. Build or resolve matching local binaries. Default to deterministic offline execution.

## 3. APIs and data model
Provide a CLI with module/scenario filters and evidence directory. Record safe JSONL lifecycle events plus bounded rendered text snapshots and a final summary. Print run location before interaction. Read-only follow mode or a documented tail interface must work from a separate process. No interactive control socket.

## 4. Algorithms and rules
Use isolated per-run state, scrub inherited credentials, bind providers to loopback, enforce deadlines and own child cleanup on success, error and interruption. Wait on observed screen and request conditions. Assert model output independently of composer echo. Cover help/settings, repeated prompts, Pi handled and unknown commands, model route behavior and a second real backend. Include targeted Rust/Bridge gates for contracts that cannot be observed solely on screen.

## 5. Fixed decisions and discretion
Fixed: a real e process, no production test bypass, no default network inference. Native Pi/Codex offline runs are required; distinguish Antigravity and DSH protocol fixtures from optional native acceptance. Directory layout, flags and observer format are local choices.

## 6. Verification and documentation impact
Run representative positive and negative checks, repeat the integrated gate, verify observer evidence and cleanup. Update doco/guides/testing.md with commands, agent matrix and limitations. Do not replace manual platform qualification.
