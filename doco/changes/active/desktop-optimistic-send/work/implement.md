# Implementation design

## 1. Baseline and goals

At 96ab0e26, Desktop::submit_draft posts a command and keeps the editor intact. Composer::accepted compares the editor with the submission before clearing it. SendFlight looks for matching text in a later transcript batch. Client::command allows one ordinary mutation at a time. The actor broadcasts a new Queued entry before its private success reply. The shared projector deliberately hides a transient queued head. No pre-existing edits in this worktree.

## 2. Overall approach

Add a bounded private outbox to each Desktop composer. Render its previews in the existing conversation footer and queue strip, outside the revision-checked transcript. Drive the FIFO on the UI thread, from capture, initial controller grant and acknowledgement. Only hand one command at a time to the existing driver. Keep native controls and slash commands on their current path.

## 3. APIs and data model

Capture editor content, prepared text, attachment handles, route and delivery together. Use local identities until the live driver binds the successful request to the new submission ID from the ordered queue update. Pass this ID through the Desktop port only. Fixtures can complete directly. Never match a bubble by body, draft equality or a predicted next ID. Only confirmed queue or transcript rows own server actions and Bot receipts. No persistent outbox, wire or service changes.

## 4. Algorithms and rules

Validate before clearing. Allow pre-attachment sends only on a new chat without an open error. Require connected control for actual dispatch. Respect the existing upload, decision and control fences. Preserve scheduling priority on the server. Retire previews on authoritative projection by ID, with a single entrance clock across handoff. Keep input history for recovery. Failure, control loss and disconnect must not let buffered input escape on another grant; preserve failed messages for explicit retry. A lost reply is not a rejection. Never overwrite a subsequent draft or infer admission from display.

## 5. Fixed decisions and discretion

Local capture changes editor behavior; only a positive acknowledgement clears a reminder. Keep the editor usable during service latency. Reuse the existing visual hierarchy and progress indicators. Local module and helper names are discretionary. No blocking decisions.

## 6. Verification and documentation impact

Exercise real Desktop key handling with delayed port events, repeated input and failure; run scoped driver, composer, Bot and remote checks, hidden Windows UI acceptance, formatting and Clippy. Update architecture, interaction, presentation and draft contracts where behavior changes. No ADR change.
