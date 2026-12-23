<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-23T02:41:33Z completed-at=- archived-at=- -->
# pi-immediate-steering

## Purpose
Shared Pi holds input until an extension boundary and can miss native queue polls. Let Pi decide when to consume input.

## Scope and acceptance
On eligible dispatch, enqueue immediately without a tool or turn event. Keep waiting inputs cancellable, dispatched input read-only, and require correlated consumption. Only proven non-delivery permits ordinary dispatch after settlement. Verify the companion and shared service paths. Label the priority Steering (插入) across user surfaces and current documentation without changing delivery identifiers or other backends.

## Result
Pending — not completed.
