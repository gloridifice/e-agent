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

On another machine, enable LAN sharing and issue an invitation. Enter the private IPv4 address with port and the code or exact password. Access is temporary by default. Turn on **Remember this host** before tapping **Pair** to request remembered access. Allow local network access if prompted. Approve the request on the host, then tap **Mount** beside an authorized project. Tap the host row to inspect its fingerprint, disconnect or remove a mount. Disconnect keeps remembered devices. To forget a host, expand its row while offline. No host service or agent runs on the phone.

Tap a mounted project to browse titles. Search includes hidden titles; Load more fetches another page. Hide and Show affect this visitor only and last until the app exits. A tablet keeps Devices beside the workspace when space allows. Tap the model row to choose a host route and effort, then New conversation. Opening history does not require a model. Use Take control if you are observing. Stop requests a host stop, not just a local cancellation.

Tap **+** in the composer to open session actions. Its label changes to **Files**, **Queue** or **Review** when something needs attention. Use this page for host file suggestions, local attachments, queue edits and pending decisions. Files imports a copy, not a persistent reference. Only the send arrow begins an upload. A tool's Preview and View image controls ask the host for the projected occurrence; a displayed path is never opened locally. Copy uses the source rather than rendered Markdown.

Foregrounding or recovering a subscription refreshes host state. If delivery is unknown, check the queue and history. **Dismiss** restores the send arrow without sending anything. Drafts are held in memory, not saved across process termination. A rapid restart while the host still retains a previous link can require an explicit Reconnect after that link expires. Do not re-pair to bypass a failed device pin.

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
