# Implementation design

## 1. Baseline and goals
At 5160da77, inspect Workspace at 5160da77, existing e-agent/e-desktop binary targets and acceptance drivers. The design starts from a clean branch. Independent component passes do not prove a usable integrated build.

## 2. Overall approach
Integrate the runtime changes, validate dependency direction and real interaction, record open qualification gaps, and deliver isolated matching Desktop, server and terminal binaries.

## 3. APIs and data model
Integrate the crate split and domain changes by ownership; map original files to their extracted destinations. Synchronize approved current specs only for shipped behavior. Keep local installation, existing user data and binary release paths working without crates.io releases.

## 4. Algorithms and rules
Review cross-branch changes before merging. Preserve controller identity, uncertainty barriers, historical records, drafts and native access limits. Use isolated local test state and matching binaries. Do not modify running previews or make paid requests.

## 5. Fixed decisions and discretion
Preserve IPC and existing history compatibility. No new implicit grants or submission retries. Names and internal module layout are discretionary. All data paths stay bounded; prefer direct Rust values. Blocked: none.

## 6. Verification and documentation impact
Independent acceptance on integrated code, baseline comparison, scoped regressions, workspace formatting and Clippy, fresh build, isolated startup and final diff audit. The integration owner updates current architecture, runtime contracts and affected guides after verification.
