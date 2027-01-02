# iOS LAN visitor

Use Apple Silicon macOS, full Xcode with an installed iOS simulator runtime, Python 3 and Rust. Initialize `vendor/yummy-gpui`. From the repository root:

```sh
rustup target add aarch64-apple-ios-sim
export IPHONEOS_DEPLOYMENT_TARGET=17.0
udid=$(xcrun simctl create 'e Visitor' com.apple.CoreSimulator.SimDeviceType.iPhone-16 com.apple.CoreSimulator.SimRuntime.iOS-18-2)
xcrun simctl boot "$udid"
xcrun simctl bootstatus "$udid" -b
python3 tools/mobile/ios.py --device "$udid"
```

Choose an installed runtime and device type (`xcrun simctl list`). Without `--device`, packaging stops at `target/aarch64-apple-ios-sim/debug/e-mobile.app` under the Cargo target directory. `--release` selects the optimized profile. Build this package independently: `cargo tree --locked -p e-mobile --target aarch64-apple-ios-sim -e features` should not enable `e-client/local` or `e-runtime/local`. Workspace-wide feature unification is not the shipping configuration.

On another machine, use a matching Debug or Preview Desktop and LAN-enabled service. Enable LAN sharing and issue an invitation. Allow local network access on the phone. If **LAN devices** appears, tap it and select a host by name and address. Check the address against the invitation. If the host does not advertise Bonjour or the network blocks discovery, enter its private IPv4 address and port manually. Enter the code or exact password. Access is temporary by default. Turn on **Remember this host** before tapping **Pair** to request remembered access. Approve the request on the host, then tap **+** beside an authorized project to mount it. Tap **…** on the host to inspect its fingerprint, disconnect or remove a mount. Disconnect keeps remembered devices. Use **Forget host** in the offline host details to forget one. No host service or agent runs on the phone.

Tap a mounted project to browse titles. On iPhone, swipe from the left edge to go back one page, or drag back toward the edge to cancel. In the model picker, the same gesture steps back one level. Recent conversations appear at the bottom. Search includes hidden titles; **Load more** at the top fetches another page. Tap the clock in search to browse hidden conversations. Tap a row or its **+** to restore and open it. Tap **…** on a conversation for **Hide conversation**, **Show conversation** or **Mark as to-do**. Visibility and reminders are private to this visitor and last until the app exits. Tap **TODO** in the chat header to toggle the reminder. A successful message submission from this app clears it. The list shows live activity beside each title and elapsed work time when available. On a wide screen, use the project tree to switch conversations and the globe to manage devices. Tap the agent at the right end of **New conversation**. Choose an agent icon, a provider, a model and, when offered, a thinking effort. **Agent default** skips the model list. Tap the left side to start. The model button in the composer opens the same picker. Tap anywhere in the left arrow column to go back one level; close cancels the selection. Opening history does not require a model. Use **Take control** if you are observing.

Tap **+** in the composer for **Image** (Photos), **Clipboard image** or **File**. The app imports a copy, not a persistent reference. Paste plain text into the composer. An upload begins only when you send. Type `@` followed by part of a path to insert a reference to a file or folder in the authorized host project. This does not upload a file or search file contents.

An approval card replaces the composer until you respond. Questions appear above the composer. Collapse a question to read the conversation without losing your answers. **Other / Note** is available only when the agent accepts text alongside a choice. Review a multi-question batch before sending it. Answering or cancelling leaves your draft untouched.

While work is running, tap the lightning bolt for Steering. Hold it and choose **AfterTurn** to queue a message or **Stop** to review an interruption. Use the pencil to edit a waiting message or **Withdraw** to remove it. If the agent can only withdraw several Steering messages together, check the count before confirming. **Discard** on a queued task result prevents its return to the agent, not the original work. Confirm **Stop all** to interrupt the host task, stop its subtasks and discard waiting messages.

Compact mode groups adjacent calls by activity and shows live thoughts. Tap a step to expand or collapse its calls. Tap a tool row for Preview or an inline thumbnail for the authorized image. Use **+** and **−** to zoom, drag the enlarged image to pan, and tap the percentage to fit it again. A displayed path is never opened locally. Tap a user message to reveal Copy. Copying a reply uses the original Markdown. A check mark confirms the copy.

Switching apps keeps the current conversation, expanded work and Preview open while the connection is healthy. If the connection drops, the app hides remote content until the host confirms access and provides a fresh view. If automatic recovery fails, tap **Reconnect** in the project to retry a remembered host. You may need to **Take control** again. Temporary access can require a new invitation.

If delivery is unknown, check the queue and history. **Dismiss** hides the warning. It is not required to send a new message. Drafts are held in memory, not saved across process termination. A rapid restart while the host still retains a previous link can require an explicit Reconnect after that link expires. Do not re-pair to bypass a failed device pin.

Remove only the simulator you created:

```sh
xcrun simctl shutdown "$udid"
xcrun simctl delete "$udid"
```

## Run on an iPhone

Pair the phone with Xcode and enable Developer Mode. Prepare a local signing project:

```sh
rustup target add aarch64-apple-ios
python3 tools/mobile/ios.py --xcode
```

Open the printed `eMobile.xcodeproj` in Xcode. Select the **eMobile** target, open **Signing & Capabilities**, choose your development team and keep automatic signing enabled. Use the generated private bundle identifier and leave Keychain Sharing off. Select the paired phone as the destination and run. If the phone reports an untrusted developer, verify that the developer under **Settings → General → VPN & Device Management** matches your own signing account before trusting it. Do not trust an unfamiliar developer. When testing on a [private LAN](ios-acceptance.md#physical-iphone), review the local network prompt on the phone. Never send account credentials, signing keys or profiles to another operator.

Xcode packages the already linked Rust executable; run `--xcode` again after source changes, then rebuild in Xcode. The generated project stays in the Cargo target directory so subsequent builds retain the selected team and bundle identifier. Removing that project or switching Cargo profiles can create a different app identity. `--unsigned` alone produces an unprovisioned device bundle, not an installable or App Store package. Neither a build nor simulator launch verifies device permissions, signing or lifecycle.
