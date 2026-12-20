<!-- doco:lifecycle v=1 created-at=2026-12-19T15:12:37Z completed-at=- archived-at=- -->
# Service-owned LAN device identity

## Purpose
Desktop and the local service open the same private identity separately. Visiting a host can read the Keychain on every connection attempt, especially disruptive for ad-hoc signed macOS builds. Keep the key in the local service and decouple storage from LAN operations.

## Scope and acceptance
- One local e-server lazily obtains and reuses one verified identity per state root for inbound and outgoing LAN connections. Pairing, returning connections and recovery use that owner. Desktop requests operations over same-user IPC and receives public status and authorized remote data, never private keys or an arbitrary signing API. Local-only use and fixtures need no LAN key.
- Preserve existing Windows DPAPI and macOS Keychain identities by default. Offer explicit macOS opt-in to an owner-only application file, with a warning about same-user access. Import an existing identity only with explicit consent, verify the same fingerprint before switching, keep the original intact, and fail closed on errors. Once selected, file mode works across restarts without Keychain access. No silent fallback or rotation.
- Preserve LAN authentication, consent, pins, trust, workspace boundaries, disconnect, replay and recovery semantics. No changes to dictation credentials, agent secrets, LAN cryptography, Release visibility or unrelated UI. Update local IPC compatibility and current ownership, storage and operation documentation.
- Verify isolated first use, concurrent access, reopen, failure and migration paths, real service-mediated connections and regressions. Independent acceptance must identify the candidate tested and any platform gaps. Never exercise a user's actual identity or credentials.

## Result
Merge `69ede16` integrates candidate `0c32425` with the observer and remote inspection changes from `ebd6189`. Windows loopback verification is recorded in [tasks](work/tasks.md). Native macOS checks and independent acceptance are pending; this change remains active.
