# Queue ownership

## Baseline and goals
Pi must receive eligible steering immediately. Interrupting the main run must not depend on a successful dequeue.

## Overall approach
Serialize operations in the shared actor. Keep the single native slot separate from the waiting tail. Desktop renders private confirmation results rather than selecting a policy per backend.

## APIs and data model
Target Steering and AfterTurn separately by submission ID. A single-use review captures controller, generation, target and the ordered Steering IDs. StopMain does not own child cancellation.

## Algorithms and rules
The native companion resolves withdrawal versus finalization by ID. Only evidence of consumption creates an echo. Preserve in-flight correlation after discarding visible input, without offering it again.

## Fixed decisions and discretion
Esc selects one class by presence. Neither failure nor a cancelled review falls through. Stop All remains distinct.

## Verification and documentation impact
Exercise the service with a deterministic Pi peer; verify Desktop separately. Update interaction, presentation and runtime contracts.

Blocked: none
