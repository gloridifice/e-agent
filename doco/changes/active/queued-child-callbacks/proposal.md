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

## Result
Pending — not completed.
