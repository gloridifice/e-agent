# Implementation design

## 1. Baseline and goals
`crates/e-server/src/shared_session/actor.rs` fans out native facts including bodies. History has summaries only. Desktop transcript detail strings stay resident. Preserve the existing desktop row grouping changes while fixing missing edit paths.

## 2. Overall approach
`e-server` publishes immutable tool facts on a blocking worker before broadcasting lightweight metadata. `e-runtime` shares scoped file access and DTOs. Both native clients resolve references outside painting. No new IPC connection per preview.

## 3. APIs and data model
`ToolSnapshot::load(root, conversation)` verifies the conversation, IDs and fact pair. The descriptor names an optional call and result. Store it with the display label in a nullable SQLite record column, outside the exported record body. Bump IPC version; existing records have no descriptor.

## 4. Algorithms and rules
Process one write per actor at a time, retaining native order while accepting controls. Strip large reference, JSON, diff and output bodies. Pair calls and results in the current run. Missing data degrades to metadata, not a live workspace read. Keep snapshots through restart and clean up on deletion.

## 5. Fixed decisions and discretion
Local files, opaque IDs, server ownership and session lifetime are required. File layout and UI loading indicators are implementation choices. No automatic eviction or reuse across conversations. Blocked: none.

## 6. Verification and documentation impact
Exercise isolated native IPC, replay, reopening, legacy migration, deletion and path validation. Check desktop and terminal preview behavior. Update architecture, storage, IPC and presentation contracts. Do not touch the installed service or default database.
