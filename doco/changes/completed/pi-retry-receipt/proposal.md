<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-21T08:36:28Z completed-at=2026-12-21T08:57:58Z archived-at=- -->
# pi-retry-receipt

## Purpose
Pi can emit agent_end before automatic retries finish. The host holds an early result receipt until agent_settled, but the companion closes the HTTP request after eight seconds. Discarding the receipt then produces a false failure and delays queued work even when Pi finishes normally.

## Scope and acceptance
Accept and promptly acknowledge a validated early Pi receipt on the owning live offer, independently of the HTTP connection. Only mark the batch consumed once both receipt and native settlement are present, in either order. Keep ownership checks, retirement, missing-receipt deadlines and no replay intact. Restore the existing runtime contract without changing retry policy, public interfaces or storage.

Reproduce the lost receipt and verify that a retry lasting beyond the companion timeout settles once, with no false failure or delay to the next callback. Verify missing or mismatched receipts cannot cause consumption. Exercise the actual Pi callback path in isolation and run scoped regression checks.

## Result
The owning Pi offer acknowledges a validated receipt without waiting for native settlement. It consumes the batch only after both signals arrive. Retirement, the missing-receipt deadline and no replay are unchanged.

Verification: Windows Desktop with installed Pi 1.10.0 and an isolated loopback model reproduced the false `Unreconciled` result after an injected HTTP 503 and an 11.03-second native retry. The queued prompt waited another 15.11 seconds. With the fix, an 11.12-second retry kept the result `Delivered` until settlement, then consumed it once without a warning or replay. The queued prompt began 0.47 seconds after recovery. The retry and normal command cases passed visual review. No hosted inference was used.

The scoped service fixture failed before the fix and passed afterward: both receipt orders settle, a ready second callback runs promptly, and missing, mismatched or duplicate receipts cannot consume an offer. Interruption, binding retirement and companion tests also passed. The service fixture ran directly because Cargo's test command encounters a pre-existing compile error in the unrelated terminal binary.
