# Implementation

## Baseline and goals

`actor.rs` retires a failed worker, leaving an uncertain scheduler head. Desktop reads that head as a blocking decision even when no decision exists. Stop All tries to cancel the in-flight identity. Keep delivery state and scheduling evidence intact; project the actor's cleanup and recovery phase separately.

## Overall approach

The actor distinguishes native decisions, a fresh-send boundary after retirement, live work with unconfirmed settlement, and a cleanup hold. Desktop offers a non-destructive way to leave these states and an explicit, confirmed last-resort operation. Keep ordinary recovery and explicit stopping distinct.

## APIs and data model

Use a reserved shared session status field through the existing bounded extension-status envelope. Emit ordered changes and include the current value in replacement snapshots. Older frontends can decode the frame. Desktop does not offer `ForceEnd` without this service advertisement. No LAN authority or wire-version change. Desktop captures the control generation and binding on opening confirmation and checks the current fence before sending.

## Algorithms and rules

Stop All drops waiting messages and requests native cancellation. Do not try to withdraw an uncertain or dispatched input. Force End bypasses native waits via the service's existing owned shutdown handles and waits for teardown. Do not turn a task join without cleanup evidence into a cleanup receipt. Use the storage retirement ledger to exclude an old binding from future execution, independently of whether its outcome or cleanup was proven. A new controller submission can select a fresh binding after retirement; background launches and Bot management do not receive that authority. This does not change the original delivery state. Ordinary recovery retains the unsent queue; explicit stop discards it. No recovery path can widen control, decide a review, resend old input, or remove history. The Desktop preserves any pending queue edit and embedded panels when closing a blocked tab.

## Fixed decisions and discretion

No native backend or delegation coordinator changes. LAN retains ordinary stopping and approvals only; the last-resort force operation is local. Remove the private recovery handshake from all peers. Only a new controller message requests continuation. Never interpret it as tool permission, workspace trust, takeover or Force End.

## Verification and documentation impact

Exercise shared scheduling and shutdown with isolated worker fixtures and Desktop with its GPUI test harness. Update the current runtime, interaction and architecture documents. Native end-to-end acceptance and final Desktop delivery belong to integration.
