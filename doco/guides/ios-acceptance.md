# iOS acceptance

Run from the checkout being accepted on Apple Silicon with Xcode. The default is loopback for disposable simulators with an installed iOS runtime. It does not qualify physical devices, routing or signing. For a separate manual run on a consenting owner's test phone, follow [Physical iPhone](#physical-iphone). Use only synthetic prompts, files and projects in either mode.

## Execution host

Build the real `e-server` and test-only manager. Run the last line only for a simulator:

```sh
export PATH="$(dirname "$(rustup which cargo)"):$PATH"
export DYLD_FALLBACK_LIBRARY_PATH="$(dirname "$(rustup which cargo)")/../lib"
export CARGO_BUILD_JOBS=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export IPHONEOS_DEPLOYMENT_TARGET=17.0 CARGO_NET_OFFLINE=true
cargo build --locked -p e-agent --features lan --bin e-server
cargo build --locked -p e-client --features lan --example mobile_acceptance_host
target/debug/examples/mobile_acceptance_host target/debug/e-server
```

The manager creates an owner-only `/private/tmp/emh.*` run. The service gets a fresh home, state, config, project and native Pi JSONL peer; it does not start Desktop or load account credentials. Only `Synthetic Project` is registered through same-user management. By default the service listens on an ephemeral `127.0.0.1` port without discovery broadcasts. The manager saves the Pi `fixture` and `lab` providers through the live service catalog API. Both have a `sample` model, but only `fixture/sample` offers thinking levels. `fixture/alternate` has no effort menu. The fixture never executes `echo sample` or calls a model provider.

The manager publishes the address and one-time code in `invitation.json` (0600). On loopback this is the relay address; use it instead of the underlying listener to exercise reply loss. Do not print the file or record the code in shared evidence. Issue another invitation with `issue`. Watch `Status:` lines for the pending request, then type `allow ID` or `deny ID` with that request's number. Consent is never automatic. Only approve the request made by your test device. `disconnect FINGERPRINT` closes an admitted link; `revoke FINGERPRINT` also removes trust. These are production management operations, **not** packet loss or faults at a delivery-acknowledgement boundary.

For automation without an interactive terminal, create a separate private run directory and FIFO; keep the writer open for the lifetime of the host:

```sh
umask 077
control=$(mktemp -d /private/tmp/emctl.XXXXXX)
mkfifo "$control/in"
exec 3<>"$control/in"
target/debug/examples/mobile_acceptance_host target/debug/e-server <&3 >"$control/host.log" 2>&1 &
host_pid=$!
# After reviewing the pending request in host.log: printf 'allow %s\n' "$request" >&3
# At the end: printf 'quit\n' >&3; wait "$host_pid"; exec 3>&-
```

## Physical iPhone

1. Use a separately [signed test build](mobile-ios.md) with its own app identifier and no real bookmarks or data. Get permission from the device and network owners first. Use a trusted, isolated private LAN that permits peer UDP traffic. **Discovery is active:** on non-loopback the service attempts UDP broadcasts to port 47621 every two seconds with `Mobile QA Host`, its public fingerprint and listening port, not the invitation code. It also publishes a Bonjour hint on the sharing interface. These hints do not authenticate a host.
2. Stop any previous manager with `quit` and wait for it to exit. Each run has a new identity even though the name repeats. In Devices, Disconnect then Forget only confirmed old fixture entries; never replace an unexpected pin. Keep the same manager alive throughout recovery checks.
3. Set `MAC_IPV4` to the Mac's address on that LAN, **not** the phone's address. Use a single numeric address in `10/8`, `172.16/12` or `192.168/16`, without a port. Start one manager in the foreground:

   ```sh
   target/debug/examples/mobile_acceptance_host target/debug/e-server --bind-private "${MAC_IPV4:?set the Mac LAN address}"
   ```

   The service binds directly to that address on an ephemeral UDP port. There is no relay or reply fault injection. Check `Status:` for the exact IP, assigned port and only the synthetic project enabled. If prompted, have the owner review macOS Local Network and incoming connection requests for the expected test process and the iPhone's Local Network request for the test app. Allow only with explicit permission. If denied or unexpected, stop and record the blocker; do not disable the firewall or reset permissions.
4. Read the current run's `invitation.json` privately on the Mac. In **LAN devices**, choose the matching host and verify that the address is filled without a pairing request. Compare it with `address` and type `code`. If discovery fails, record that separately and continue with manual entry. Avoid shared clipboards, recordings and logs. If the invitation expires (five minutes) or was used, type `issue` and reread the file. Verify the pending request before deciding. Follow [Product observations](#product-observations), matching the phone's host fingerprint to the current manager identity and checking `incoming` and `wire` through foreground and relaunch. Record device model, OS, revisions, outcomes and gaps separately from simulator results. Do not claim lost-reply coverage on this route.
5. Revoke the test visitor with `revoke FINGERPRINT`, check reconnect is refused, then Disconnect if active and Forget this fixture on the phone. Type `quit`, wait for exit and verify `invitation.json` is gone. Delete only this run's printed directory after private evidence review. After an interrupted run, verify its manager and matching `e-server --state-dir .../emh.*/state` have exited before removing leftover files or starting another host. Never stop unrelated services or bulk-delete temporary directories.

## Simulator

Create one device at a time. The runner records and validates the identity of the device it creates; it never targets `booted`, opens Simulator.app or connects to a physical device. Use `--runtime` if not running iOS 18.2. Run `settings-smoke.json` separately to check real touch, OCR and foreground automation without the e app or host.

```sh
runner=tools/acceptance/mobile/simulator.py
phone=$(python3 "$runner" create phone)
python3 "$runner" run "$phone" tools/acceptance/mobile/settings-smoke.json --bundle com.apple.Preferences
python3 tools/mobile/ios.py
# APP is its path, HOST is the printed /private/tmp/emh.* run directory:
python3 "$runner" run "$phone" tools/acceptance/mobile/iphone-pairing.json --app "$APP"
python3 "$runner" run "$phone" path/to/plan.json --app "$APP" --invitation "$HOST/invitation.json"
python3 "$runner" delete "$phone"

pad=$(python3 "$runner" create pad)
python3 "$runner" run "$pad" tools/acceptance/mobile/ipad-rotation.json --app "$APP"
python3 "$runner" delete "$pad"
```

A plan is a JSON array of steps. `launch`, `activate`, `terminate`, `home`, `portrait`, `landscape`, `swipeUp`, `swipeDown`, `edgeBack` and `cancelBack` take no arguments. The last two drag from the left edge and release beyond or short of the return threshold. `tap` and `expect` take visible `text` and an optional timeout in seconds; OCR matches ignoring case and spaces. `absent` checks continuously for its timeout. For unlabeled inputs and icons, inspect a fresh screenshot (`xcrun simctl io <owned-uuid> screenshot <private-path>`) and use `point` to tap or `hold` to long-press with normalized `x`/`y` coordinates in the app's displayed orientation. `type` takes synthetic `text`; `address` and `code` type the supplied invitation fields without putting them in the plan. `capture` names a screenshot attachment. System diagnostics are disabled. XCTest outputs and failure screenshots may still record typed fixture secrets; keep all `ui.*` logs and `.xcresult` bundles private. The Settings smoke plan only tests the runner. The iPhone pairing plan uses a fresh, unpaired app to check cancelled and committed edge swipes in Help, validation and access to Pair while editing. It does not submit a code. Relaunch before entering a real fixture invitation.

## Product observations

- Before consent no project is available. Cancel or deny the first request and verify it clears at the host. Reissue and enable **Remember this host** if it is off. Approve the request, tap **+** beside the project to mount it, then open the project. Use **…** on the host to reveal its fingerprint and management actions.
- Open an existing conversation as observer, then explicitly take control. A new conversation starts under its creator's control. In the model sheet choose Pi → `fixture` → `sample`, check the effort list and close without changing the selection. Choose Pi → `fixture` → `alternate` before sending one synthetic message such as `inspect once`. Observe `checking workspace` while work is still live; expand the command step, open the tool detail and verify authorized Preview shows `echo sample` and `sample output`. Copy the preview, verify the check mark and clipboard text, then return. Approve the one-time read of `sample.png`, check that the review disappears, and open the inline thumbnail. Check the separate command and image steps and their expand/collapse controls. Hold the lightning bolt, release without sending, choose **Stop** and confirm **Stop all**. For that run, `$HOST/wire` must contain exactly `fixture/alternate: inspect once`, `read-once True` and `abort`, on separate lines. If another model was intentionally selected, use its actual ID in the expectation. No native dispatch or abort should be inferred from a button tap alone.
- Before stopping the fixture, leave the command step expanded with its `command` detail visible. Run `iphone-foreground.json` with `--bundle dev.eagent.mobile` on the running phone simulator. Check that Home and reactivation keep Preview open, Back returns to the expanded group, and another round trip preserves the expansion. Verify the draft and role separately. Disconnect the remembered visitor from the host, check the old transcript and controls disappear, then use **Reconnect** in the project. Verify the conversation reopens as observer without a second prompt.
- Also terminate and relaunch with the remembered, mounted host. The previous link may still occupy its slot during the recovery window. If the visitor is offline, verify controls are absent and retry Reconnect after `incoming` clears on the host. Compare the synthetic visitor fingerprint in successive host `incoming` states and confirm no new consent or extra Pi dispatch. That checks identity continuity, not the Keychain protection class or lock behavior. After revocation, retry must not silently repair trust. Check narrow and wide presentation separately.
- Record unsupported actions and unexercised cases as such. The fixture keeps the turn open until stopped. While it is running, queue a follow-up, edit it and remove it before stopping. The fixture must receive no second prompt. For the simulator-only lost-reply case, follow the steps below instead of sending the follow-up over a healthy link.

## Lost queue acknowledgement

1. While the first turn is running and its review is resolved, enter a distinctive follow-up in the composer. Hold the lightning bolt and inspect the **AfterTurn** and **Stop** options visually; a negative OCR match for “Send” cannot verify their absence. Issue `drop-replies` in the manager and wait for `Relay: drop-replies` before tapping **AfterTurn**. This keeps the visitor-to-host direction open.
2. Check that Waiting for host changes to Reconnecting without a Send control. A remembered host offers **Retry now**. Issue `restore-replies` within the continuation window. Try automatic recovery and, on a separate run, tap **Retry now** during the interruption. Do not submit again.
3. After reconnect, verify the delivery warning, original draft, no Send control, and a single matching waiting item above the composer. Remove that item and stop the running turn. The warning must remain until explicitly dismissed. Verify the original draft is still present and compare the complete native log as above.
4. Use the [adapter checks](testing.md#loopback-visitor-recovery-on-macos-and-linux) for the separate expiry case with fresh consent and explicit takeover. Do not report those as simulator tests.

Record the app and host revisions, simulator type/runtime, steps, observations and the fixture `wire` comparison. Keep the evidence directories private, and stop the host (`quit`) and delete your simulator after the run. Remove the printed temp directories when the synthetic evidence is no longer needed.
