<!-- doco:lifecycle v=1 created-at=2026-12-17T14:06:58Z completed-at=2026-12-21T08:41:02Z archived-at=2026-12-21T08:41:07Z -->
# Shared tool permissions

## Purpose

Ordinary agents should be able to run unattended. A missing review, simultaneous requests or a disconnected client must not masquerade as a user denial.

## Scope and acceptance

Both clients expose one default-on user preference. The service authorizes only validated, owned native command, file and turn permission reviews, including ordinary managed children. Manual mode keeps native reviews answerable. Verify Codex launch evidence and prevent a background shell bypass. Do not change trust, authentication, native rules, constrained launches or OS policy. Keep non-tool decisions explicit. Explain the effect on existing bindings. Preserve request identity through concurrency, withdrawal, disconnect and control transfer. Show safe refusal diagnostics and a complete blocking desktop review. Verify with isolated tests and hidden rendering; no hosted inference or user profile changes.

## Result

The Codex native policy and manual review checks, deployed DSH WebSocket scenarios and connected desktop and terminal checks passed. The recheck found that Cursor and DSH ACP could send a second refusal when an answered request returned after settlement. Both adapters now retain request identities until the next prompt, and the same probes observed only one reply. Independent sign-off on the corrected candidate was not obtained; the owner accepted this limitation for archival.

## Verification
Recorded Windows checks covered real Codex CLI with a loopback endpoint, deployed DSH bridge simulations, connected clients and scoped adapter tests. Developer reruns found one response per repeated request ID after the fix; these were not independent sign-off.
