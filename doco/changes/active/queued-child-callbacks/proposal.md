<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T08:40:52Z completed-at=- archived-at=- -->
# queued-child-callbacks

## Purpose
[Issue #42](https://github.com/gloridifice/e-agent/issues/42) describes repeated parent wake-ups during parallel work. `e_delegate_batch` already lets the parent wait for a known group. Independently dispatched children still wake the parent separately even when several results are already waiting. Send those results together without delaying the first available result.

Defer implementation until both planned refactoring rounds have landed. Recheck the delivery and Desktop paths against that baseline before starting.

## Scope and acceptance

- Preserve explicit delegation groups. Wait for all confirmed outcomes, including failures and cancellations, then deliver once in submission order. Never split an explicit group or attach unrelated results to it.
- For ordinary shared conversations, at each idle or Steering dispatch take the longest consecutive prefix of ready independent child results eligible for the same destination that fits one message. Preserve queue order across parent turns, child agents and models. Stop at an explicit group, command or session watch. Never wait for more results, skip a row or modify an in-flight message.
- Budget the formatted message against transport limits and conservatively estimated remaining context where available. Use the existing 64 KiB callback budget as a safety ceiling when context is unknown. Do not treat a storage page or explicit delegation count as a batch limit. Preserve each normal single-result summary without extra truncation. If another result would overflow, leave it and the rest queued. Preserve existing single-result handling when no merge is possible.
- Reserve and settle each delivery together under the existing receipt rules. Preserve individual task identities and outcomes. Release proven unsent results together; never replay uncertain delivery. Do not change command, watch, Bot or recovery-input scheduling, or enforce a particular number of model replies.
- On Desktop, reuse the thin vertical line between activity icons. Connect members of an explicit group in the task strip and members of each actual child callback in the transcript, whether explicit or automatic. Never connect separate deliveries or singletons. Preserve grouping on reattachment and history reopen.

Verify that three results queued across turns enter as one callback while a fourth child is still running. With room for only two, verify two ordered deliveries without loss or duplication. Also check immediate singleton delivery, explicit group isolation, uncertain receipts and Desktop connectors live and after reopening. Update the runtime, interaction and presentation contracts when implemented.

## Development verification

The implementation builds on the merged lifecycle and observer changes at `f1d65be4`. It uses the existing delivery claim rather than persisting a second kind of delegation group. Explicit membership travels with task updates and snapshots; transcript rows use the batch that actually entered. The new metadata requires [local IPC 73 and LAN protocol 15](../../../specs/runtime-and-adapters.md#shared-session-ipc), so upgrade the service, clients and LAN peers together. No ledger migration is required.

The actor and projection checks covered 3+1, a 2+1 context split, multi-page selection, both Pi size limits, watch and command boundaries, reversed explicit-group settlement, non-write repair and uncertain receipts. The isolated Pi `callback-batches` fixture exercised two parent turns, a fourth child blocked until callback entry, snapshot replacement and paged history. Codex `grouped-delegation` exercised the explicit path. In the [hidden Desktop fixture](../../../../crates/e-desktop/fixtures/child-callbacks.json), only Build and Test shared a task-strip line. The three-result and two-result deliveries had separate connectors and Last had none. Typing with background work still offered Send.

Independent acceptance is pending. Check live entry, reattachment and history reopening in both activity display modes. Fixture evidence does not establish live provider or physical-device behavior.

## Result
Pending — not completed.
