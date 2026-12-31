# Implementation design

## Baseline and goals

Baseline `beb945a7` starts at history schema 32 and local IPC 71. Bot facts currently belong to `workspace_bots.conversation` and arrive through the local Bot catalog and `e_bot`. Issue #42 is being developed separately: reconcile schema and IPC numbering and test both migrations when integrating.

## Overall approach

- `e-agent-store` owns project resolution, memory operations and migration. Reuse the existing canonical Git common-directory or non-Git directory resolver; reject scratch, temporary and indeterminate paths. Keep the project key independent of conversation lifecycle. Trusted manual callers can select the existing Bot mapping or a local execution directory; the actor always resolves its own execution directory and checks its expected Bot owner when applicable.

## Algorithms and rules

- The existing immediate versioned SQLite upgrade transaction snapshots legacy rows and joined ownership into one owner-only migration file before table replacement, validates the saved snapshot and compares the rewritten rows and ownership before dropping legacy storage. No snapshot for empty legacy memory. On retry reuse an identical snapshot, or replace it from the still-authoritative legacy transaction; after commit never repeat the migration. Keep the database's newer-schema refusal.

## APIs and data model

- Use the local catalog request channel for management and the shared config lock for the global preference. Preserve an explicit `project_memory` Boolean; durable installation classification supplies the unset default. Do not reset the setting on onboarding cancellation or failed save.
- Select the memory inventory at binding preparation and refresh only at existing safe points. Separately qualify every tool call and injection with current controller/launch authority, the actual workspace, latest setting, and exact run for tools. Keep private data out of the application's history handoff. Pi and managed MCP use the same Rust registration, schema, help and argument type.
- Desktop uses one editor reachable from the local project menu and Bot profile. Observe local catalog invalidation for successful writes, with stale results fenced by the current view.

## Fixed decisions and discretion

There is no unresolved dependency on #42 before local execution. Internal naming and equivalent helper extraction are local decisions.

## Verification and documentation impact

Current architecture, runtime, configuration and interaction contracts change on delivery. Verify with isolated fixture data.
