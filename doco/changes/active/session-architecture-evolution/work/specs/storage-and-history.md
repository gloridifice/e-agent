# Typed history and storage access

## Scope and current contracts

Target for local storage, history IPC, offline commands and frontend interpretation. Keep [application transcript](../../../../../specs/configuration-and-storage.md#application-transcript), [desktop maintenance](../../../../../specs/configuration-and-storage.md#desktop-state), [task ledger](../../../../../specs/configuration-and-storage.md#application-task-ledger) and [snapshot privacy](../../../../../specs/runtime-and-adapters.md#shared-session-ipc). No new history export or native persistence format.

## Requirements

- New tool records retain a typed category and status independently of the readable summary. Carry only an already permitted, bounded display operand when available. Success, failure, cancellation, a recorded start and unknown outcome remain distinguishable. A historical start is not live work. Neither client interprets English punctuation, colors or translations as state.
- Local history with and without a preview descriptor carries the same facts. A missing blob or unavailable operand does not change the outcome or authorize a new workspace read. Branch copies carry safe facts, never source preview links. Delegated records retain their stricter generic summaries.
- Expected maintenance conflicts that affect user action have typed reasons. Distinguish private draft protection, cross-workspace delegation, outstanding work, workspace ownership, busy storage and a held lease without comparing error messages. Unknown reasons do not authorize retry of a mutation or destructive fallback.
- Distinguish non-mutating inspection, explicitly requested catalog/workspace maintenance, and operations requiring a leased conversation. The storage owner enforces transaction membership, directory checks, leases and cleanup. A UI cannot infer authorization from a prior list result. Live decisions, submission scheduling and worker launch remain outside storage.

## Boundaries, errors and compatibility

Old supported stores remain inspectable under existing version rules without migration on read-only paths. A writable upgrade preserves sequence, record identity, titles, activity, drafts, attachments, deliveries, task history and snapshot ownership. Decode recognized legacy outcomes only at the storage boundary. Unknown or damaged optional facts must never turn into success. Invalid required records still fail integrity checks.

Use matching local client and service versions for the changed history ABI. Reject a mismatch before processing actions. Do not alter the DSH protocol, native transports, public history JSON, index/part format, model handoff content or the eligibility of conversations for resume. No extra tool arguments, outputs, credentials or private decisions may enter these surfaces.

## Acceptance scenarios

### H1. Typed and legacy outcomes

Open mixed history containing successes, failures, cancellations, a child start, an unrecognized legacy suffix and a tool operand containing the old delimiter. Change summary wording while keeping typed facts fixed. Live, late-attach and reopened projections agree on known outcomes; unknown is neutral, not successful or running. Exercise both snapshot variants and a missing blob.

### H2. Upgrade and compatibility

Inspect a pre-upgrade store read-only, upgrade a copy, reopen twice and create a branch. Compare watermarks, safe outcomes, ledger and preview ownership. Read-only inspection leaves the schema unchanged; failed migration leaves no partial schema. Old and new histories remain readable with the new binaries. An incompatible peer fails negotiation. Compare equivalent CLI exports and handoffs for unchanged fields and omitted private data.

### H3. Conflicts and leases

Attempt project deletion with an empty private checkpoint, a child in another checkout, a held lease and unresolved delivery in separate cases. Vary diagnostic text. Desktop still selects the correct action and each refusal leaves the affected histories intact. A changed temporary directory identity prevents removal. A canceled wait after submission is not proof that a storage job rolled back.

### H4. Offline independence

With the service unavailable, list resumable conversations and inspect supported history and tasks. Verify no endpoint launch, new lease for passive inspection, task replay or native session. Independently verify explicitly authorized offline maintenance acquires the required leases. Fixture drivers create neither a database nor a service connection.

## Current-document impact

After delivery, synchronize the additive persistent format, legacy interpretation and inspection guarantees in configuration and storage, the history ABI in runtime and adapters, and responsibility boundaries in [architecture](../../../../../architecture.md). Do not advertise a new public export.
