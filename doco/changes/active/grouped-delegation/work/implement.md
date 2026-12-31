# Implementation design

## 1. Baseline and goals
The shared delegation catalog exposes one child per call. The task ledger makes each settled child ready independently. Add an explicit closed group without changing single-child delegation.

## 2. Overall approach
`e-server` uses the shared catalog, admitted-parent gate, and single-child launch validation for Pi and MCP. SQLite reserves all members, return rows and child transcripts together under the existing capacity limits. Native startup failures become member outcomes.

## 3. APIs and data model
`e_delegate_batch` takes 2–8 ordinary child argument objects. A scope-bound tool ID and ordered argument-bound member IDs support idempotent repeats; altered requests are rejected. Schema v33 adds optional batch identity and order to return rows without creating returns for existing tasks. Older binaries need a complete pre-upgrade state backup to roll back.

## 4. Algorithms and rules
The last confirmed outcome assigns contiguous ready sequences in submission order, in the same transaction. The existing ledger forbids delivering an unconfirmed child outcome. When any member is uncertain, hold the others until they finish, then leave the group inspectable and unreconciled. Reopen classifies unfinished members without restarting them. This also applies if the application stopped before it could confirm child cleanup. Automatic and recovery delivery use the existing claim and settlement fences; neither can claim part of a group. Explicit discard drops an unreserved group. Stop All suppresses pending and late returns. Proven-unsent ordinary groups can follow the conversation; no native attempt, authority or receipt can. Bound each member's provider projection without changing stored summary limits.

## 5. Fixed decisions and discretion
Single delegation, command delivery, and Bot assignments retain their existing lifecycle. No fail-fast or open membership. Private assigned briefs cannot use this tool.

## 6. Verification and documentation impact
Verify isolated Pi and MCP fixture calls and ledger recovery, then update the runtime, interaction, storage and architecture contracts.
