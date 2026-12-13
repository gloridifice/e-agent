# Implementation design

## 1. Baseline and goals
At d106e5e, live_transcript.rs accepts running admissions or regular echoes. actor.rs consumes only admitted submissions. actor/records.rs forwards slash bodies to the Pi adapter, whose RPC prompt can fall back to inference.

## 2. Overall approach
Keep dispatch identity and durable transitions in LiveTranscript and queue advancement in the actor. Validate against the owning binding’s current native catalog and protected command policy at a trusted boundary, not just completion UI.

## 3. APIs and data model
Use existing prompt IDs, session, operation, binding and semantic events; Pi may omit operation on some events. Keep no-run ownership transient and use a truthful existing terminal non-consumption disposition in storage. Do not mark an echoed input rejected. No schema or IPC change is intended.

## 4. Algorithms and rules
Only matching no-run plus confirmed settlement may close local handling without a run. Recheck names at execution including after reload. Fail closed if qualification is unavailable; preserve supported skill syntax and built-in controls. No wildcard slash forwarding, silent replay or synthetic success.

## 5. Fixed decisions and discretion
Fixed: no provider request for unknown names; no release from Idle alone. Helper placement and test fixture vocabulary are local choices. Do not conflate ordinary input with the separate Record restoration state machine.

## 6. Verification and documentation impact
Exercise pi_shared and targeted adapter paths. Update the Pi admission and command contract for no-run behavior. Real CLI/PTY coverage is coordinated by doco:supervised-tui-acceptance.
