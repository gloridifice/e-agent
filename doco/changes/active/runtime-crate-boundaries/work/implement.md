# Implementation design

## 1. Baseline and goals
At 5160da77, inspect crates/e-server/src/backends, native_process, native_acp, permissions/handlers and workspace manifests. The design starts from a clean branch. Server-private imports couple six native implementations to product orchestration.

## 2. Overall approach
Extract six production adapter crates, a common SDK and ACP implementation. Preserve the existing external application entry points and disable crates.io publication without disabling local or GitHub builds.

## 3. APIs and data model
Keep RuntimeHandle and Binding as the host boundary. Put generic transport/protocol operations and shared launch utilities in e-agent-adapter; move ACP transport, request correlation and standard shared decoding into e-agent-acp. Use a narrow dialect trait for vendor differences. Move implementations into crates/adapters/e-adapter-{name}, no peer or server dependency. Keep registration at the host composition edge.

## 4. Algorithms and rules
Move code with Git-detectable renames; isolate storage and usage via explicit inputs or shared independent utilities. Narrow exports; no per-frame boxing, service callbacks under locks or global plugin registry. Disable Cargo publishing and its release-only hooks for all workspace packages.

## 5. Fixed decisions and discretion
Preserve IPC and existing history compatibility. No new implicit grants or submission retries. Names and internal module layout are discretionary. All data paths stay bounded; prefer direct Rust values. Blocked: none.

## 6. Verification and documentation impact
Verify isolated package checks, all six production dependency edges, packaged binary entry points, offline installability and existing release automation for binary packages. The integration owner updates current architecture, runtime contracts and affected guides after verification.
