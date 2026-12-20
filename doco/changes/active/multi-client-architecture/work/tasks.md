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
- [x] 2.2 Split visitor and host management; implement scoped proxy and direct providers.
  - Dependencies: 2.1
  - Acceptance: A standalone headless visitor and desktop proxy pass [visitor and recovery scenarios](specs/client-boundaries.md#acceptance-scenarios) against an actual host; the standalone visitor requires no local service.
- [x] 3.1 Separate desktop offline access and move live service operations behind local IPC.
  - Dependencies: 1.1
  - Compatibility: Verify matching local IPC v52 and both mixed-version rejections per the [approved boundary](specs/client-boundaries.md#boundaries-errors-and-compatibility).
  - Acceptance: No production path from desktop to the server library. Existing data, exclusive access, fixture isolation, probes and local workflows satisfy [continuity](specs/client-boundaries.md#acceptance-scenarios).
- [x] 3.2 Share headless conversation state and adopt delivery outcomes in terminal composition.
  - Dependencies: 2.2
  - Acceptance: Desktop and terminal retain their own presentation. Confirm no duplicate submissions on loss, no stale row replacement and no scheduling authority outside the server.
- [x] 3.3 Extract native controls, theme values and rich content from the current desktop.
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
1.1 Verification: Ran isolated `cargo tree --locked -e normal` queries for four compositions and matched the Desktop server imports against the [baseline inventory, comparison matrix and reproduction commands](baseline.md). Checked platform guards for both LAN tests. See [independent baseline checks](acceptance-baseline.md) for the behavior exercised.

1.2 Verification: The [platform probe](platforms.md) and independent check reproduced a missing Android toolchain and no Android adapter in the pinned GPUI stack. This closes the probe, not Android support.

2.1 Verification: Independent `e-agent --test lan_service` and scoped `e-runtime` driver and `e-client` fleet tests passed for two services, consent cancellation, owner loss, stale handles, revocation, interrupted mounts and the original retry deadline. Desktop retains the service-owned visit.

2.2 Verification: Integrated the independently checked scenarios in `fc4fee9b`. On macOS with IPC v52, `cargo test --locked -p e-client --features lan,direct --lib fleet::tests` passed eight cases; both real-window cases also passed with `expired_continuation -- --ignored` as the filter and harness arguments. The regular cases passed separately with `--no-default-features --features direct` and `--no-default-features --features lan`.

- Real loopback services: control transfer, observer refusal, upload staging, remount invalidation, remembered return, revocation and changed-host rejection. After expiration, an unremembered visitor needed fresh consent and recovered history without control. With an isolated Pi process, both adapters selected a host model, streamed one prompt, rejected a mismatched Preview, read the authorized command and output, and stopped the turn. No hosted inference was used.
- Scripted loopback peer: loss after reading the submit but before its reply did not cause replay. Remount canceled the proxy download or discarded a late direct result. A separate GPUI test injected the unknown-delivery event and verified draft and warning retention after reattachment.
- Final verification in `441b579b`: all 12 fleet cases passed with ignored cases enabled. Both adapters paged the host catalog, completed a file name, approved one read, rejected a stale decision, read the image and thumbnail and committed a queued prompt with file and image uploads through a one-way fault. Within the continuation window, the original controller recovered. After expiry, temporary access required new consent and returned as observer until explicit takeover. In both cases the same history, queue ID and attachment bytes survived. Edit, stale removal refusal, valid removal and Stop produced no replay at the isolated Pi peer.
- Independent Desktop GPUI QA passed twice on `917c56aa` and again with the shared relay on `25fea655`. After the host queued a submission without the reply reaching Desktop, reopening the row restored the delivery warning, draft, control, original transcript and both queue IDs. The native trace contained only the first prompt, one denied review and abort. Durable history had one user prompt. The fixture explicitly selected the advertised model default instead of reusing an unadvertised live Pi effort. This used real transport and GPUI test input, not a physical window.

2.2 Prerequisite: Independent iPhone simulator QA confirmed a single non-synchronizing `WhenUnlockedThisDeviceOnly` Keychain entry and one remembered visitor fingerprint across app launches. [Separate loader checks](platforms.md) cover malformed storage and missing entitlements. No physical-device result.

3.1 Verification: Integrated in `5d686a61`. Independent macOS checks paired real CLI and service binaries from `ebd3bdd2` (v51) and `1ed622bc` (v52). Both matching pairs attached; both mixed pairs returned `incompatible` and closed before any application frame. Desktop's v52 `LocalHost` passed installed-agent scan, model discovery/save, usage and cancellation with synthetic native peers. Existing history and cached models remained readable offline without starting a service or changing the database. Live leases blocked deletion. Storage checks covered both v19 layouts, temporary projects, drafts and worktree tracking.

The macOS and Windows Desktop production graphs exclude `e-server`. The integrated macOS build passed fixture isolation, gallery reattachment, takeover, layout, settings, bookmarks, hidden history and draft restoration without a send. The draft test now checks startup visibility separately. The [terminal acceptance runner](../../../../../tools/accept.mjs) passed `--only settings,antigravity-tui` with the real terminal and service and an isolated ACP peer. The Windows graph is not a Windows runtime result. Live gallery and cross-platform UI acceptance remain under 3.3 and 5.1.

3.2 Verification: Independent checks on `65d26a65` passed 38 focused cases, a production Desktop build, the dependency gates, real terminal settings and ACP interactions, and installation of both CLI binaries from package archives. The subsequent lazy question iterator avoids formatting notices on a suffix-only publication. On the combined `d671757c` candidate, 41 checks passed across the shared projector, both real loopback visitors, request correlation, Desktop and terminal. The projector also built without default features. The live proxy and both adapter recovery checks above passed with the shared projection integrated in `441b579b`.

3.3 Verification: [Native candidate checks](acceptance-baseline.md) covered content, source links, packaging inputs and dependency isolation. Independent QA at `be5c50b1` also rendered the actual gallery and isolated Desktop fixtures offscreen on macOS through AppKit, CoreText and Metal. GPUI pointer and key events exercised both languages, 75–200% zoom, focus, picker selection, narrow layout, gallery and protected Preview. Copy results matched the original Markdown, code, link, table and formula sources. Missing and oversized images stayed unavailable. No service lock or history database appeared. Physical input and Windows hidden fixtures were not tested; cross-platform evidence remains open in 5.1.

4.1 Verification so far: On an iPhone 16 simulator (iOS 18.2), independent QA exercised manual pairing, cancellation, host consent and mounting against an isolated loopback `e-server`. On `ce1a5fdc`, the selected host model streamed a turn, live and historical Preview worked, Stop interrupted the turn, and foreground and pinned reconnect restored access. An observer could not send or stop before taking control. Host revocation prevented reconnect. The isolated Pi process saw one prompt and one abort, with no replay during those transitions.

On the iPad candidate `3e2486a3`, correcting XCTest screenshot orientation enabled landscape taps. The simulator paired with host consent, mounted, created a conversation, retained Send through foreground and rotation, and disconnected and reconnected. Immediate force-quit/relaunch showed Offline without write controls; explicit Reconnect after the host released the prior link restored the mounted catalog. This is not an automatic recovery pass. Both app targets built (iOS 17 minimum). [Physical device checks](platforms.md#physical-iphone-41-partial) confirmed signed installation and process launch, not a live conversation. The lost-reply follow-up below covers the simulator only.

4.2 Verification so far: On `ca0d497b` (including `f95e1549`), eleven XCTest plans passed on a disposable iPhone 16 simulator against the real loopback service and a synthetic Pi process. The controller approved one redacted review, opened the authorized 512 × 1 image, completed `sam` to `@sample.png`, attached a copy of the assistant text and queued the follow-up. The host file matched all 18 bytes before and after editing. Removing the revised entry cleared the visible queue. Stop and foreground return showed Interrupted. Hide, refresh, search and Show restored the catalog row; reopening as observer exposed no Send or Stop, and the historical image strip matched the live one. The complete Pi log showed one `inspect once` prompt on the fixture provider's alternate model, `read-once True` and `abort` in order. No second prompt ran. The app dependency checks resolved only direct client and LAN runtime features on both iOS targets. This run did not cover image paste, document import, multi-page history, fault injection or a physical network.

4.1/4.2 Recovery follow-up: The `0bfb4e00` candidate used a one-way loopback relay with the iPhone simulator, not an injected frontend event. Five XCTest plans passed. After a follow-up was submitted without receiving its reply, the app changed from waiting to reconnecting. Within-window recovery displayed the unknown-delivery warning, original draft, Stop and a matching waiting item without Send. Removing the item and stopping the original turn did not dismiss the warning. Explicit dismissal restored Send and preserved the draft. The isolated Pi log contained only the first prompt, one approval and abort. The separate expiry tests above were headless, not iOS device runs.

5.1 Verification so far: The [composition checks](acceptance-baseline.md#composition-gate) reject mixed local/direct features. All 13 `shared_session::remote::` tests passed on macOS with LAN enabled, including the previously Windows-only host stream test. That test restored the two original queue IDs after a lost reply, checked edits against the projected body, paged Preview and downloaded the original and thumbnail after the source changed. It does not exercise a frontend. Changing only IPC v51 to v52 invalidated both Windows component fingerprints and advanced both revisions in a staged release calculation. Five distribution and two crate preparation tests passed. No packaged Windows installation was tested.

The app integration passed `cargo fmt --all --check` and `cargo clippy --locked --workspace --all-targets` with non-blocking warnings. Separate `--no-deps -- -D warnings` Clippy checks passed for `e-mobile` on the simulator target and the physical acceptance host example on macOS. The independent production graphs for iOS hardware, Desktop, terminal, TUI and native UI passed. A macOS workspace check alone does not compile the iOS application path.
