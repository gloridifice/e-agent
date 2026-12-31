<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T02:34:45Z completed-at=- archived-at=- -->
# codex-profile-routing

## Purpose
Codex app-server does not accept the CLI profile selector. Local users need to delegate through a named provider without editing shared configuration or changing other threads.

## Scope and acceptance
Add an optional local Codex profile name to e_delegate. Map only route settings and the selected Responses provider from the named user file into native start/resume. Preserve application permissions and reject ambiguous or missing routes rather than silently using another provider. Verify through service tests and installed Codex with loopback inference. No automatic retries, account switching, global writes, or arbitrary configuration forwarding.

## Result
Pending — not completed.
