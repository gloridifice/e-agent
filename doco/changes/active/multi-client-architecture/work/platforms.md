# Mobile prerequisites

## Android (1.2)

On Apple Silicon, Rust 1.99.1, with `vendor/yummy-gpui` at `3fa230a`:

- `cargo check --locked -p yummy-gpui --target aarch64-linux-android` stopped in `libc` with E0463 (missing target `core`, confirmed by `rustup target list --installed`). No `adb` or `sdkmanager` on PATH, SDK at `~/Library/Android/sdk`, or configured SDK/NDK root. No SDK installed for this probe.
- `cargo tree --locked -p yummy-gpui -e normal --target aarch64-linux-android --prefix none` resolved `gpui-kit` 0.11.0 and `gpui-pre` 0.3.14, but no Android platform adapter. The kit manifest excludes both platform providers on Android. Adding `gpui-pre-platform` 0.3.14 directly would not supply one: `src/gpui_platform.rs::current_platform` selects iOS, macOS, Windows, Linux/FreeBSD or wasm, not Android (`rustc --print cfg --target aarch64-linux-android`: Android/Unix).

No renderer selected. Even with a target and NDK, qualify a compatible platform adapter in a runnable app before committing: verify touch, IME composition, surface loss/recreation and foreground redraw. None ran here. This does not block headless client or iOS work.
