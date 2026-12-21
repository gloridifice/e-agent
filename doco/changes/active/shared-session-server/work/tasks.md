# Execution tasks

- [x] 1.1 Trace the tool activity matrix for Codex, AGR and DSH against Pi.
  - Acceptance: Identify native fields, projection losses, working cases and genuine limitations for each kind in [tool activity](specs/tool-activity.md).
- [x] 1.2 Fill supported activity gaps end to end independently of the server move.
  - Dependencies: 1.1
  - Acceptance: Verify scenarios 1, 2 and 4 of [tool activity](specs/tool-activity.md) in the collapsed timeline and details, including file paths, MCP tools and searches; preserve privacy and existing Pi behavior.
- [ ] 2.1 Define the local IPC contract and implement service discovery, launch and handshake.
  - Acceptance: Concurrent launches converge on one same-user service per state directory; bounded frames, OS restrictions, incompatible versions and failed launches are handled as in [design](implement.md).
- [x] 2.2 Consolidate the adapters, native assets and packaging under e-server.
  - Acceptance: All four backends build as isolated server modules, not standalone crates; package and architecture checks cover both installed binaries and companion helpers.
- [ ] 2.3 Move conversation authority, durable writes and live operations into the server.
  - Dependencies: 2.1, 2.2
  - Acceptance: One actor/lease and at most one current binding per conversation; lazy attach, backend switching, pending decisions, delegation and storage recovery retain their existing safeguards.
  - The approved DSH ACP cutover (`doco:agy-dsh-acp-delegation`) supersedes the earlier host-plugin upgrade and its blocker. ACP tests verify sequential prompts, correlated settlement, stale decisions, process loss and incompatible launchers without replay.
  - Blocked: Ordinary Pi ASAP needs a native operation- and run-qualified consumption fence; Pi 1.6.0 correlates only custom messages, which change ordinary input behavior. See the [cutover evidence and upstream requirements](server-only-cutover.md#pi-asap-blocked-on-native-correlation).
- [ ] 2.4 Implement subscriptions, control transfer and reconnect in server and frontend.
  - Dependencies: 2.3
  - Acceptance: Two independent clients share one run. Test mid-stream attach, simultaneous takeover, stale mutation and approval rejection, pending approval across disconnect, slow reader and last-detach reconnect; no duplicate execution or snapshot gaps. Drafts and views stay independent; interactive e never hosts an adapter.
- [ ] 2.5 Show live frontend presence at the far right of application /resume rows.
  - Dependencies: 2.4
  - Acceptance: The last column after the age shows a theme-aware square: controller present (Sage), observers only (Honey), no frontends (Umber), or blank if unknown. Verify live transitions on controller detach, observer takeover and last detach, including a still-running task. Preserve the current-session prefix, marker alignment on narrow rows and the CLI listing. Listing must not acquire control or start a native session.
- [ ] 2.6 Restore side panes and branches on the shared frontend.
  - Dependencies: 2.3, 2.4
  - Acceptance: Independent side subscriptions support focus, swap and close. A fork or clone always creates an e conversation; a verified matching native checkpoint can also seed an independent native session. See [branch points, fallback, and backend evidence](side-branches.md). The loading pane owns its draft and explicitly submitted inputs; failure or cancellation does not send them.
  - Verification: Windows PTY with real Pi and Codex and offline model fixtures exercised native fork and clone, the historical chooser, first-send history, one startup-queued prompt without replay, chooser cancellation, and preserved side input on source disconnect. Earlier PTY checks covered new pane creation, independent drafts, focus, swap, close, Preview restoration, and narrow-terminal recovery. Scoped storage, shared Pi, Antigravity branch IPC, Codex steering, and DSH bridge tests passed. The DSH branch fixture verified an independent writable session without inherited model context or replay. Broad Codex and Antigravity runs still failed in their managed-child scenarios; no live model or live DSH host was used.
- [ ] 3.1 Verify integrated behavior and synchronize delivered contracts.
  - Dependencies: 1.2, 2.5
  - Acceptance: Verify [tool activity](specs/tool-activity.md) scenario 3, process-level sharing and restart from an existing store; check platform IPC, packaging and affected backend paths. Run scoped tests, workspace formatting and Clippy and applicable native adapter checks. Update current architecture, specs and affected guides; document native limitations and any unverified platform behavior.

Remaining controller steering, startup and removal of the in-process fallback are sequenced in the [server-only repair plan](server-only-cutover.md). The [native-control repair](native-controls.md) restores shared Pi compaction and reload plus frontend rejection cleanup; it does not complete the remaining capability migration. The [prompt-record repair](prompt-records.md) restores binding-local Pi skills, extension commands, macros and temporary routes under server ownership. Provider sign-in and sign-out are not migration targets: the retired `e` commands and dedicated authentication flow were removed in favor of native CLIs. DSH uses the separate ACP cutover noted above. Shared Pi and Codex MCP management is described in the [MCP repair](mcp.md).

## Verification
Tasks 1.1 and 1.2: see [tool activity evidence matrix](tool-activity-matrix.md) for source fields, native limits and fixture coverage. Re-ran the Codex/ACP native fixtures, DSH adapter tests (18 passed), collapsed-row/Preview test, bridge trim tests (7 passed) and both bridge synchronization checks successfully. Cross-client/reopen verification remains in 3.1; the deployed-plugin checks are historical.

Task 2.1: see [IPC verification](ipc-verification.md). Windows handshake, autostart and endpoint reuse passed, and a restricted Windows token was denied access to the live pipe and private state directory. Linux cross-check passed; a Unix runtime test step was added to CI but has not run here. Separate-account and remote-pipe denial, and Unix runtime behavior, still require verification. The handshake-only build was the tested 2.1 checkpoint. Protocol v2 added conversation traffic; v3 adds cursor and snapshot attachment.

Task 2.2: see [consolidation checkpoint](consolidation.md). The scoped architecture and native adapter tests passed. The isolated Windows crate verifier exited 0, checked the extracted DSH bridge, built all four crates using packaged sources, and ran both extracted binaries with `--help`. All eight Pi helpers in the archive matched the checkout. Formatting and workspace Clippy passed with the unrelated warnings listed in the checkpoint. After moving both binary targets to `e-agent`, the [crate verifier](../../../../../tools/verify-crate-packages.mjs) installed both from the packaged `e-agent` on Windows and ran their help commands. The scoped architecture checks and all five relocated process test targets passed.

Task 2.3 is in progress: see [session ownership](session-ownership.md) for shared Codex, [server delegation](server-delegation.md) for the task coordinator, [shared Pi](shared-pi.md) for Pi's ordinary-prompt route, [shared Antigravity](shared-antigravity.md) for the ACP parent route and settlement evidence, and [shared DSH](shared-dsh.md) for the bounded DSH route.

Task 2.4 is in progress: the Windows [Codex concurrency fixture](session-ownership.md#verification) verified one takeover winner at one generation, stale generation/binding/approval rejection, healthy stream continuity across slow-controller eviction, and durable settlement before last-detach reconnect. Both the retained suffix and the expired-cursor snapshot recovered the one run. Same-incarnation reconnect with an unchanged private composer also passed in Windows ConPTY after slow-reader eviction. [Default cutover](default-cutover.md) records the no-flag launch and two-client checks; [private draft persistence](private-draft-persistence.md) records the frontend checkpoint and relaunch checks. Task 2.3 and the combined release gate remain open.

Task 2.5: see [resume presence](resume-presence.md). The read-only service test and the gated Windows ConPTY runs passed the picker presence, scope, subscription replacement, private draft, and pending-admission checks. The [paired default candidate](default-cutover.md#integrated-windows-candidate) subsequently passed the live presence transitions and reopened the still-running queue without an opt-in flag. Its terminal checks also cover a Codex-to-Pi switch with a running child. Task dependencies and the combined release gate remain open.
