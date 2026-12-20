# Mobile prerequisites

## Android (1.2)

On Apple Silicon, Rust 1.99.1, with `vendor/yummy-gpui` at `3fa230a`:

- `cargo check --locked -p yummy-gpui --target aarch64-linux-android` stopped in `libc` with E0463 (missing target `core`, confirmed by `rustup target list --installed`). No `adb` or `sdkmanager` on PATH, SDK at `~/Library/Android/sdk`, or configured SDK/NDK root. No SDK installed for this probe.
- `cargo tree --locked -p yummy-gpui -e normal --target aarch64-linux-android --prefix none` resolved `gpui-kit` 0.11.0 and `gpui-pre` 0.3.14, but no Android platform adapter. The kit manifest excludes both platform providers on Android. Adding `gpui-pre-platform` 0.3.14 directly would not supply one: `src/gpui_platform.rs::current_platform` selects iOS, macOS, Windows, Linux/FreeBSD or wasm, not Android (`rustc --print cfg --target aarch64-linux-android`: Android/Unix).

No renderer selected. Even with a target and NDK, qualify a compatible platform adapter in a runnable app before committing: verify touch, IME composition, surface loss/recreation and foreground redraw. None ran here. This does not block headless client or iOS work.

## iOS identity (2.2 prerequisite only)

`cargo build --locked -p e-runtime --features lan --target aarch64-apple-ios-sim`, native macOS `cargo check --locked -p e-runtime --features lan` and `cargo fmt --check -p e-runtime` passed. Simulator Clippy reported eight existing warnings outside LAN; `-D warnings` failed on those.

Xcode 16.2, fresh iPhone 16 simulator, iOS 18.2: linked the simulator build into a disposable Xcode app with no shared Keychain groups. On two launches via `xcrun simctl launch --console`, four concurrent background calls to `Identity::load_or_create` agreed on one public fingerprint across launches. Each identity refused `listen`. A non-sync Keychain query confirmed `WhenUnlockedThisDeviceOnly`. Changing only this app's test item to `WhenUnlocked` caused load failure; restoring protection recovered the same fingerprint. Invalid data failed twice without replacement. A separate bare executable lacking Keychain entitlement returned -34018 without fallback.

Call the blocking loader off the UI and async loops. The iOS path argument does not namespace identities; keep the default app-private access group and no Keychain sharing. No host support, visitor admission, device-lock behavior or physical device acceptance demonstrated.

## iOS device libraries (build only)

With Xcode 16.2 and the iPhoneOS 18.2 SDK, the direct client and native UI also built for physical-device ARM64. The Rust 1.99.1 standard library for `aarch64-apple-ios` was staged outside the checkout and checked against the local toolchain manifest. With that target installed, the equivalent command is:

```sh
IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build --locked -p e-client -p e-native-ui --no-default-features --features e-client/direct --target aarch64-apple-ios
```

`vtool -show-build` on an arm64 object from each of `e-client`, `e-runtime` and `e-native-ui` reported platform `IOS` and minimum OS 17.0, not the simulator. This is library evidence only. No device was connected during that check.

## Physical iPhone (4.1, partial)

With `e4e9d272`, `python3 tools/mobile/ios.py --xcode` generated a local signing project. The unsigned Xcode build preserved the Rust binary, icon and license files byte for byte. With the owner-selected team, Xcode built a provisioned app and `codesign --verify --strict` passed. CoreDevice installed e Mobile 0.2.1 on the paired iPhone 15 Pro and confirmed its private test bundle. The first launch was denied (CoreDevice 10002). After the owner confirmed developer trust, CoreDevice launched the signed app and a separate filtered process check found one running e Mobile executable. Launch alone does not verify the screen, Keychain behavior or a live network session.
