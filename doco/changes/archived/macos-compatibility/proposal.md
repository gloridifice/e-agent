<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-18T14:43:03Z archived-at=2026-12-21T07:27:49Z -->
# macos-compatibility

## Purpose
Make the native terminal, service and GPUI application usable together on Apple Silicon Macs. Today they build but reject system temporary roots, rely on a terminal PATH and Windows key delivery and only package Desktop and speech for Windows.

## Scope and acceptance
- Establish a lightweight headless platform layer in e-runtime; migrate shared executable search, environment, shell detection, system path handling and common process mechanics while retaining adapter policy and Unix/Windows isolation. Support Finder startup and separate development storage. Reject unsafe paths as before.
- Provide reachable macOS terminal bindings, compatible enhanced and legacy input, a working input probe and repeatable Darwin PTY acceptance. Verify actual e + e-server with native Pi and controlled responses including commands, multiline input and routing.
- Adapt native desktop menus, keyboard, clipboard, text input, window behavior, terminal shell selection and PTY lifecycle. Exercise an actual macOS window and service with isolated state, editing and shell interactions, not only a build or mocks.
- Deliver microphone permission handling, cloud dictation and verified Whisper and SenseVoice helpers, a CLI tarball and signed app bundle in a DMG, reproducible CI and a conditional Developer ID and notarization path. Verify packaged executables, local helper operation and bundle integrity on Apple Silicon. Preserve existing Windows and Linux paths and add regression checks.
- Target macOS 14+ arm64 first. No GUI rewrite, wire change, credential migration, Windows-only hidden driver or DSH ACP port, Intel release or public upload. Physical keyboard delivery across terminal brands, hardware/permissions, hosted providers, remote CI, Developer ID and Apple notarization require their own evidence; distinguish unavailable external gates from local results.

## Result
Delivered the shared platform layer, isolated macOS development storage, terminal input alternatives, native Desktop integration, supervised Unix workers, speech helpers and Apple Silicon packaging. The release path separates signing from compilation and execution. Independent acceptance on macOS 14.7.4 passed real PTY and native Desktop workflows with installed Pi and loopback responses, process cleanup, mounted ad hoc DMG and CLI checks, and synthetic speech inference with both packaged engines. Workspace formatting, Clippy and scoped regression checks passed. No public release was made. Physical terminal and device testing, hosted services, other operating systems, hosted CI and Apple distribution trust remain separate external gates.
