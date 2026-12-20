# Execution tasks

- [x] 1.1 Record production dependency closures, service/fixture baselines and a desktop visitor capability matrix.
  - Design: [implementation](implement.md)
  - Acceptance: Identify each server import, offline requirement and current owner; record reproducible baseline checks for [composition and continuity](specs/client-boundaries.md#acceptance-scenarios).
- [x] 1.2 Probe Android backend compatibility independently of the iOS delivery path.
  - Dependencies: 1.1
  - Acceptance: Record actual build, input and surface lifecycle evidence or a concrete blocker; no unsupported renderer commitment.
- [x] 2.1 Extract outbound link policy and portable framing while retaining desktop service ownership.
  - Dependencies: 1.1
  - Acceptance: Existing service pairing, cancellation, owner loss, bounded recovery and resource isolation pass without desktop direct dialing or wire changes.
- [ ] 2.2 Split visitor and host management; implement scoped proxy and direct providers.
  - Dependencies: 2.1
  - Acceptance: A standalone headless visitor and desktop proxy pass [visitor and recovery scenarios](specs/client-boundaries.md#acceptance-scenarios) against an actual host; the standalone visitor requires no local service.
- [ ] 3.1 Separate desktop offline access and move live service operations behind local IPC.
  - Dependencies: 1.1
  - Blocked: A prior v51 service accepts the handshake but cannot answer the new local catalog request. See the [pending compatibility decision](#local-catalog-compatibility).
  - Acceptance: No production path from desktop to the server library. Existing data, exclusive access, fixture isolation, probes and local workflows satisfy [continuity](specs/client-boundaries.md#acceptance-scenarios).
- [ ] 3.2 Share headless conversation state and adopt delivery outcomes in terminal composition.
  - Dependencies: 2.2
  - Acceptance: Desktop and terminal retain their own presentation. Confirm no duplicate submissions on loss, no stale row replacement and no scheduling authority outside the server.
- [ ] 3.3 Extract native controls, theme values and rich content from the current desktop.
  - Dependencies: 1.1
  - Acceptance: Gallery and desktop fixtures preserve styling, copy source, links, unavailable resources and interaction; UI has no client, runtime or server dependency.
- [ ] 4.1 Compose the iOS remote client and demonstrate a real session on a simulator and device.
  - Dependencies: 3.2, 3.3
  - Acceptance: Manual pairing, workspace, observe/control, send, streaming, Preview and foreground recovery satisfy [visitor and recovery scenarios](specs/client-boundaries.md#acceptance-scenarios). Record simulator and physical evidence separately.
- [ ] 4.2 Finish permitted remote capabilities against the baseline matrix.
  - Dependencies: 4.1
  - Acceptance: Verify authorized files, images, model selection, session management, queues and decisions. Record outstanding parity gaps rather than treating the first conversation as full acceptance.
- [ ] 5.1 Verify all compositions and synchronize delivered contracts.
  - Dependencies: 1.2, 3.1, 4.2
  - Acceptance: Pass [all scenarios](specs/client-boundaries.md#acceptance-scenarios), isolated build and dependency checks, existing desktop/TUI regressions, formatting and Clippy. Update architecture, affected specs and guides; disclose missing evidence.

## Verification
1.1 Verification: Ran isolated `cargo tree --locked -e normal` queries for four compositions and matched `rg -n 'e_server\b' crates/e-desktop/src` against the [baseline inventory, comparison matrix and reproduction commands](baseline.md). Checked platform guards for both LAN tests. See [independent baseline checks](acceptance-baseline.md) for the behavior exercised.

1.2 Verification: The [platform probe](platforms.md) and independent check reproduced a missing Android toolchain and no Android adapter in the pinned GPUI stack. This closes the probe, not Android support.

2.1 Verification: Independent `e-agent --test lan_service` and scoped `e-runtime` driver and `e-client` fleet tests passed for two services, consent cancellation, owner loss, stale handles, revocation, interrupted mounts and the original retry deadline. Desktop retains the service-owned visit.

2.2 Verification: Both adapters passed `cargo test --locked -p e-client --features lan,direct --lib fleet::tests` against loopback hosts. Covered control transfer, observer rejection, upload staging, remount invalidation, remembered return and revoke. Still outstanding: model send/stream/stop, successful Preview, changed identity, uncertain writes, expired continuation and retirement during a transfer.

2.2 Prerequisite: The iOS visitor identity builds and the implementation's isolated simulator checks passed. The independent attempt timed out before launch. No physical-device result.

3.1 Verification: Independent storage checks passed for leases, both v19 layouts, temporary projects, drafts and worktree tracking (use a canonical system temporary directory outside Git). The offline CLI listed history without creating state. The separate desktop IPC candidate passed probe cancellation and lease checks, but is not integrated. A draft UI assertion at `drafts/tests.rs:159` also fails on the unchanged baseline.

3.3 Verification: [Native candidate checks](acceptance-baseline.md) covered rich content, copy, links, protected resources, fixture behavior and gallery builds. The macOS and iOS simulator native UI dependency checks, site build and license staging passed; current docs point to the moved assets. Live gallery styling and Windows hidden fixtures remain unverified.

## Local catalog compatibility

The design assumed existing negotiated IPC would suffice for detached catalog operations. In candidate `fc43f1fe`, both endpoints advertise v51. Independent testing against the previous service completed the handshake but `LocalCatalog::Installed` closed without a reply. This also affects model, usage and save requests; offline storage extraction and LAN visiting do not require these messages.

Pending approval: prefer a local IPC version bump to v52, with matching CLI, Desktop and service binaries upgraded together and old services stopped before relaunch. Test both mixed-version directions for rejection during negotiation, plus matching-version operation. Leave LAN admission and persisted formats unchanged. If v51 interoperability is required, design capability negotiation before sending any catalog request. Do not substitute an offline write or fall back to embedded server code.
