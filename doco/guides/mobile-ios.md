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

On another machine, enable LAN sharing and issue an invitation. Enter the private IPv4 address with port and the code or exact password. Tap Temporary to switch to remembered access before pairing. Allow local network access if prompted. Approve the request on the host, then mount an authorized project. Disconnect keeps remembered devices. No host service or agent runs on the phone.

For a hardware build, install `aarch64-apple-ios` and use `--unsigned`. This produces an unprovisioned app, not an installable or App Store package. Device testing requires separate developer provisioning and signing with a private app identifier and no shared Keychain groups. Simulator launch does not verify device permissions, signing or lifecycle.

Remove only the simulator you created:

```sh
xcrun simctl shutdown "$udid"
xcrun simctl delete "$udid"
```
