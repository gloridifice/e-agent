# Implementation design

## 1. Baseline and goals
Pi dispatch_worker/steering.rs transfers a single command. Prove clears the step clock but not the ledger entry clock. Generic expiration retires a committed binding. The companion redacts withdrawn items but forgets finalized IDs. The actor treats unresolved non-discarded input as fatal. Prior WAL work is independent.

## 2. Overall approach
Keep one gate owner and original step. Add an opt-in committed-steer timeout hook returning a fresh Frame for a read-only check or exact quarantine. Validate scope, deadlines and RPC uniqueness under the ledger lock; serialize on the control writer before releasing the slot. Fence obsolete checks and retire wire IDs. Only matching finalized evidence can replace missing admission replies. Give exhaustion a dedicated gate retirement and runtime event, never a fabricated proof. Re-evaluate enclosing settlement if it was waiting for this operation. Preserve independent withdrawal and transport failure fences.

## 3. APIs and data model
Use a private SteerSkipped receipt scoped by Attempt. The durable exclusion is keyed by conversation and delivery operation.

## 4. Algorithms and rules
Pi owns the retry count and nonce. The companion remembers identities within the binding, checks without text and redacts skipped queue entries at finalization and context construction. Keep memory bounded. The actor matches operation and run, removes only the affected submission or reservation, and notifies the user. Keep the uncertain delivery row with an additive exclusion from unresolved work, never retire the binding. Use existing Unreconciled task storage.

## 5. Fixed decisions and discretion
No client protocol changes or outstanding design questions. Check requests must never contain the original text. Local helper names are discretionary.

## 6. Verification and documentation impact
Exercise real companion handlers and a clock-controlled peer, the installed loopback Pi fixture and service tests. Update runtime, interaction and storage contracts; no architecture ownership or ADR change.
