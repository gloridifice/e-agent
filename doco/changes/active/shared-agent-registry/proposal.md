<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-16T05:59:04Z completed-at=- archived-at=- -->
# shared-agent-registry

## Purpose
Desktop and terminal enumerate agents independently. Users need one persistent way to opt out of an agent and its metadata probes without losing existing work.

## Scope and acceptance
Both clients use a shared registration policy from config.toml, enabled by default. Desktop Agent settings list every built-in and apply edits immediately after successful persistence. Registered agents alone participate in new selection, fresh conversations and detached discovery. Both clients refresh supported catalogs without a conversation and preserve cached data on failure. Native-only agents must remain usable without speculative connections. Existing sessions and history survive disabling; no credential or runtime protocol changes. The desktop Providers menu links to settings, omits synthetic Default rows and handles an empty registry. Verify scoped registration, persistence, discovery, selection and merge compatibility; document the shared contract.

## Result
Pending — not completed.
