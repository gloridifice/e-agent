# Implementation design

## Baseline and goals
The clean dev/main baseline 2185faf7 has runtime local_ipc and background_process, backend-specific executable resolution, Unix EventStream, GPUI MacPlatform and portable-pty, and Windows-only packaging and speech helpers. No new workspace dependency edge. Keep e-runtime headless, e-frontend responsible for chords and adapters responsible for validation. Keep IPC peer checks, session protocol, frontend-private drafts and workspace identities unchanged.

## Overall approach
Use compile-time platform modules, shared Unix behavior and narrow macOS overrides. Keep frontend integration and verification separate from the service. Run independent input, desktop and packaging work in parallel, integrating in dependency order.

## APIs and data model
- Add e_runtime::platform with small static functions for effective PATH, executable lookup, default shell and system aliases. Use OsStr/PathBuf and Option for absent executables. Prefer explicit overrides and inherited absolute entries, supplement macOS GUI search with trusted installation locations. Pass PATH to child commands, including sibling service and PTY; no global env mutation, startup shell script, cwd fallback or global mutable service. Only factor identical process operations; lifetime and interruption stay in their owners.
- Storage normalizes only system-owned /tmp and /var aliases to their expected /private targets on macOS, never user symlinks or workspace identity. Detect Cargo profiles for a separate macOS development state and config under Application Support; explicit overrides win independently. Keep production config and state locations. Reject insecure ancestors and roots, preserving Windows portable logic.

## Algorithms and rules
- Use TUI-specific macOS alternatives through the shared mapping loader before user overrides; keep osmain and desktop Command semantics. Request disambiguated input where supported, pop flags on restore, keep one input owner, preserve independent bracketed paste. Probe production Unix events. Do not equate PTY input with terminal-specific physical keys.
- Add macOS GPUI application menus and platform-aware edit and terminal behavior. Preserve native marked text, app focus arbitration and Cmd+W versus quit; support macOS clipboard image formats under existing limits. Filter shell presets by OS; reuse the Unix PTY and ensure closing a session cleans up owned work. No synthetic service events or persistence changes for fixtures.
- Bundle arm64 CLI, service, Desktop and both voice helpers; sign nested code before pinning helper digests and signing the outer app. Keep app-local executable discovery, opt-in microphone access with usage text, and cloud mode without helper requirements. Package via local tooling and CI, default ad hoc signing for development; require explicit release credentials for notarization and fail closed on errors. No publishing during this change.

## Fixed decisions and discretion
Keep the existing GPUI frontend, IPC, adapter contracts and per-user storage. Local helper names, module layout and equivalent implementation details are discretionary. No blocking design decisions.

## Verification and documentation impact
Use scoped tests, real PTY and isolated service/desktop workflows, helper inference and package inspection. Use the existing contracts as the baseline, including approval, storage privacy and shutdown. Record observable evidence and limitations separately. Synchronize architecture, configuration, interaction, development and validation guides for delivered facts.
