# Execution tasks

- [x] 1.1 Normalize typed tool observations, availability and review reasons for all clients. Keep approval evidence independent, maintain the existing scope of authority and explicit native restrictions.
  - Design: [implementation](implement.md)
  - Acceptance: Do not infer authorization from titles, UI strings or redacted fields. Preserve current non-disclosure rules; no raw argument dumps. Never grant an unverified request. Prefer compatible optional additions, no persistent migration. Keep permission and presentation policy separate.

- [x] 2.1 Verify integration and synchronize current documentation
  - Dependencies: 1.1
  - Acceptance: Verify synthetic DSH other-kind events against installed native shape, approval levels, pending withdrawal, late updates, Preview/restore and private field exclusion.

## Verification
Verification: Broker, client withheld-preview, TUI result refresh and Desktop stale-click regressions passed. DSH fixtures, captured read replay and installed 0.2.2-rc.5 loopback passed. Independent visual review of `tools-dsh`, `approval-dsh` and `history-dsh` on 464d0a4f confirmed a visible filename, denial followed by continued work, explicit review-only Preview and correlated history calls. The review was Manual, not a proof of automatic Full approval. Raw DSH commands remain review-only by contract. Updated runtime and presentation specs.
