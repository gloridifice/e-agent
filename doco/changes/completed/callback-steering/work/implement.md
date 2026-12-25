# Implementation design

## 1. Baseline and goals
The shared actor in e-server schedules durable task returns at idle. Pi subagents.mjs requests followUp. Native user steering already targets active runs.

## 2. Overall approach
Keep task ownership in the actor. Select active steering before idle delivery when eligible. Let each adapter handle its native transport and confirm consumption.

## 3. APIs and data model
Use Pi custom messages with deliverAs: steer and Codex turn/steer. Keep the existing task ledger, IDs, untrusted envelopes and callback history. Correlate native evidence separately from user queue entries.

## 4. Algorithms and rules
Check pause, binding, epoch, user queue and native readiness before reserving a batch. Serialize delivery. Preserve command batching and permissions. Do not replay uncertain writes. An idle wake must not duplicate a steered result.

## 5. Fixed decisions and discretion
No interruption to deliver results, no synthetic user prompt. Keep existing idle delivery for unsupported routes. Adapter-private correlation details are local choices.

## 6. Verification and documentation impact
Exercise active and idle delivery, pause and duplicate prevention with scoped service and adapter checks. Update architecture, runtime and interaction contracts for verified behavior.
