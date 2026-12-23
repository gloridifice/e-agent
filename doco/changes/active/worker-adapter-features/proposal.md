<!-- doco:lifecycle v=1 created-at=2026-12-23T07:51:12Z completed-at=- archived-at=- -->
# Keep adapter features inside the worker

## Purpose
Native support is described in capability reports, implemented in separate command handlers and sometimes checked again by backend name in the session actor. These decisions can disagree. Adding a native operation should force an explicit choice in each adapter without making the server maintain another list of implementations.

The motivating case is a message submitted while a turn is running. Today an actor can rule out steering by backend name before the worker sees the request. Conversely, sending a command to a worker proves neither that the native agent accepted it nor that it consumed the message. The actor needs evidence about this attempt, not a copy of the worker's implementation inventory.

## Scope and acceptance

### Ownership

- Give each of the six native adapters an explicit, immutable table of behavior. Require ordinary input and interruption at compile time. Bind each optional feature to a typed implementation or explicitly declare it unsupported. Separate steering from withdrawal. Share stateless behavior across workers of the same adapter; keep mutable protocol state private to each worker.
- Let an asynchronous feature own its native workflow, including multiple requests, waiting for evidence, validation and error handling. Give it a cloneable handle to one binding's context, not exclusive access to the whole context across a wait. Context methods use short internal locks for local transitions only. The worker keeps driving I/O, other eligible operations, deadlines and shutdown.
- Keep the feature table entirely behind the existing asynchronous runtime boundary. The server decides whether an operation is appropriate for the conversation. It requests the operation without looking up its implementation. The worker checks native support and current availability, then executes it or reports a correlated outcome.
- The worker owns the transport, native identifiers, handshake, native preconditions and correlation with native replies. The server owns the logical conversation across worker replacements, the controller lease, submission identity, queue order, confirmation scope, history and recovery. The same worker behavior may serve multiple conversations; their state must never be shared.

### Behavior to preserve

- Replace server implementation checks with operation-specific handling of success, unsupported, unavailable, failure and uncertainty. Unsupported steering must not lose a queued message; temporary refusal must not cause a retry loop; ambiguous delivery must never trigger automatic replay. An explicit withdrawal failure must not select a different message or interrupt the run. Main interruption must not depend on successful withdrawal.
- An ASAP request can still succeed as ordinary input after a definitive refusal to steer. A user who explicitly asks to withdraw a message, by contrast, must learn when that action cannot be performed. A refusal to withdraw says nothing about whether the original input was delivered. AfterTurn remains server-owned until ordinary dispatch.
- Changing the active adapter in a conversation must not require a different actor type. No feature lookup, behavior-table reference, static bitset or extra support round trip is added to the server. Keep negotiated native facts needed by existing clients and safety checks.

### Definition of done

- Pi, Codex, Claude Code, Cursor, Antigravity and DSH explicitly bind each shared native operation. Adding a required operation breaks an incomplete build; adding an optional slot forces each adapter to implement it or opt out. A missing handler cannot cause native I/O or terminate the worker.
- Demonstrate two isolated sessions sharing behavior, unavailable operations without polling, late and out-of-order replies, and interruption during pending input. Check native write counts as well as client-visible queue and transcript outcomes. Preserve authorization, native protocol qualification, public client interfaces and persisted data.

### Out of scope

No new native capabilities, plugin system, mandatory uniform native I/O loop, rewrite of frontend shortcuts, change to the meaning of Stop All, or relaxation of agent admission. This refactor does not turn backend-specific launch, trust or protocol constraints into optional features.

### Design decisions

- Use a closed, typed manifest, never an additive builder with implicit omissions. A new optional field must also break every incomplete adapter build. For an existing operation and wire vocabulary, a new implementation belongs in that adapter's feature, manifest, private state and tests, not in shared dispatch or another feature's internals.
- The kernel defines common admission and transition rules. Each worker keeps a binding-local operation ledger. A feature receives the exclusive right to advance its attempt, supplies qualified native facts and can transfer responsibility for late completion. No lock spans a wait. Losing a future does not cancel a native effect.
- Register native event ownership with the feature. Record evidence in wire order before waking waiters. Reserve main-stop capacity separately from normal traffic and worker shutdown. Recheck each frame before irreversible writer commitment and preserve uncertainty through verified recovery. No new public client protocol or persistent format.

## Result
Pending — not completed.
