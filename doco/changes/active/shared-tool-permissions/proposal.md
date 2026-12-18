<!-- doco:lifecycle v=1 created-at=2026-12-17T14:06:58Z completed-at=- archived-at=- -->
# Shared tool permissions

## Purpose

Ordinary agents should be able to run unattended. A missing review, simultaneous requests or a disconnected client must not masquerade as a user denial.

## Scope and acceptance

Both clients expose one default-on user preference. The service authorizes only validated, owned native command, file and turn permission reviews, including ordinary managed children. Manual mode keeps native reviews answerable. Verify Codex launch evidence and prevent a background shell bypass. Do not change trust, authentication, native rules, constrained launches or OS policy. Keep non-tool decisions explicit. Explain the effect on existing bindings. Preserve request identity through concurrency, withdrawal, disconnect and control transfer. Show safe refusal diagnostics and a complete blocking desktop review. Verify with isolated tests and hidden rendering; no hosted inference or user profile changes.

## Result

Independent acceptance is still open. The first review found a Codex command-policy bypass, missing manual approvals, inconsistent setting displays, missing DSH WebSocket reviews and lost attribution in long desktop reviews. The fixes passed development checks. The independent recheck stopped before a verdict and exposed two more DSH cases: late requests after turn end and nested Code Mode calls. Both now have regression fixes awaiting independent verification. See [remaining checks](work/tasks.md#remaining-independent-checks).
