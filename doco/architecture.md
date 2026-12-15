# Current architecture

This document records implemented ownership and data flow. Exact behavior belongs to the linked contracts, source, tests, generated artifacts, and command help.

## System

```text
e (e-agent) --------> e-tui -------------> e-runtime
   |                                           ^
   +-------------------------------------------+
   |                                           |
   +----------------> e-server library -------+
                          ^
                          |
e-server (e-agent) -------+

e-tui + e-desktop ---> e-frontend (content and bindings)

e-desktop (GPUI) ----> e-runtime + e-server storage
      | same-user IPC
      +--------------> e-server process

Native backend modules in e-server:
DSH host <-> bridge/ <-> WebSocket <-> dsh
Pi process <---------- JSONL stdio <-> pi
Codex app-server <---- JSONL stdio <-> codex
Antigravity ACP <----- JSONL stdio <-> antigravity
```

## Rust workspace

- `e-runtime` owns headless requests, semantic events, capability descriptions, binding and operation envelopes, and bounded worker channels. Its headless session client owns staged attachment, live and history cursors, request fencing and private reply correlation for both native frontends. Each subscription owns one negotiated connection. Frontends own retry cadence, display batching, private drafts and effects. The runtime has no workspace dependency.
- `e-frontend` owns shared semantic highlighting, the action registry, binding defaults, parsing, scope resolution, diagnostics and effective key labels. It depends on neither client, their UI frameworks, the runtime nor the server. Native input adaptation, focus, theme resolution, layout, caching, scheduling and effects stay in the clients.
- `e-tui` owns event projection, frontend state, interaction, rendering, and terminal scheduling. When experimental image display is enabled at startup, the frontend starts terminal graphics negotiation after terminal setup. The frontend input owner handles replies, and the terminal owner composes both formula and image overlays after text-only presentation capture. A bounded worker prepares visible conversation images through an application-owned file loader. Preview effects and presentation deadlines are frontend events, not backend facts. Image and syntax worker completion wakes the frame scheduler; live layouts use results only for matching source.
- `e-agent` owns the IPC frontend, config, clipboard, local shell, Preview file resolution and terminal-local effects, including Herdr pane status. It can probe adapter model directories independently of conversation workers and keeps the last successful directory per backend in application storage. The frontend keeps the next-send selection separate from the live binding. The session actor schedules submissions with captured agent, model and effort. A qualified cross-agent handoff among Pi, Codex and Antigravity reserves a settled source, prepares a separate candidate, commits the binding and retires the source before sending. Antigravity attaches a fresh session on this path. Binding epochs separate native event ownership from the durable conversation and its transcript. For Git workspaces, project identity is separate from execution location; a worktree switch retires the binding without replacing the conversation.
- The Pi module owns Pi RPC DTOs, bounded JSONL framing, native worker and process lifecycle, native metadata discovery, fork/clone, and fallback recovery. Pi remains the authority for credential discovery, resource reload, MCP, and native tools. Provider sign-in and sign-out are native CLI workflows, not application operations. Side questions use a separate tool-free request.
- The DSH module owns DSH wire conversion, WebSocket transport, service acquisition and release, bridge setup and cleanup. Its separate experimental ACP path shares stdio JSON-RPC and process ownership with Antigravity. Authentication, permission mapping and prompt settlement stay in the owning adapters. The application consumes semantic events instead of either protocol's DTOs.
- The Codex module owns app-server threads, streamed turns, interrupt settlement, approval conversion, and bounded native history export. Its headless factory checks workspace scope on resume and verifies constrained child launch policy. The Antigravity module owns ACP negotiation, catalog and prompt conversion, permission decisions, and the distinction between a prompt response and unsettled background work.
- `e-desktop` is a private Windows-first GPUI frontend. It uses the pinned `yummy-gpui` submodule, not a WebView. Local terminal tabs use a native GPUI grid backed by `alacritty_terminal` and a desktop-owned `portable-pty` shell. Their lifetime, input and output are independent of the conversation service. A background driver reads the shared store for the project index and model catalog and owns desktop edits to [shared model and paste preferences](specs/configuration-and-storage.md#desktop-state). Conversation attachments, submissions and native controls use the same local IPC endpoint as `e`. Confirmed [project history deletion](specs/configuration-and-storage.md#desktop-state) is an offline storage operation that requires exclusive conversation leases. Each chat owns session, composer, transcript, viewport, Preview, gallery and motion state. The desktop coordinates focus and window effects across chats. A retired tab's event key cannot address its replacement. Both drivers project changes through the same [ordered transcript port](specs/presentation.md#shared-content). `yummy-gpui` owns the reusable option-list surface and shared highlight mechanics, not the actions they accompany. A separate, explicitly selected fixture driver implements the same frontend command/event interface without opening the service or history store.
- Both CLI executable targets (`e` and `e-server`) belong to the `e-agent` package and ship together. The `e-server` executable delegates its entry point to the `e-server` library, which depends only on `e-runtime` among workspace crates in production. Its four backend modules are isolated from one another. The private ACP transport owns bounded stdio framing, request IDs, and process cleanup; backend modules retain session, permission, and settlement policy. All interactive startup uses same-user local IPC. The server actor holds the conversation lease, lazily launches the native worker, records correlated events and relays supported binding-scoped decisions. It owns application history handoff and can reopen compatible Pi sessions and Codex threads on activation; the adapters own native persistence and policy. The actor owns the bounded submission queue and its progress projection. After a Pi, Codex or Antigravity worker fails, the actor holds queued work until a new send, obtains controller confirmation for unresolved deliveries and uses a fresh native binding with application history. Storage keeps retirement separate from the original delivery outcome. The application resume picker uses a separate read-only presence watch; confirming another row replaces the subscription, not the server-owned worker. Service errors do not fall back to an in-process worker. The storage, artifact, and history implementations live in `e-server`; offline CLI access does not need to start the service.
- Each conversation actor serializes the effects of its state owners. The subscription set owns control generations, request fences, peer history cursors and bounded replay. The binding lifecycle owns worker handles, startup evidence, deadlines and fresh-only recovery. A handoff keeps the source authoritative during preparation. Only a committed destination can replace it, and dispatch waits for source cleanup. The scheduler owns ordering, dispatch identities, steering withdrawal and echo correlation. The operation coordinator keeps native route confirmation, controls, Record execution, MCP management and DSH cancellation mutually exclusive, with a separate controller-scoped shell hold. The task coordinator owns result offers and receipts; the registry admits independent sessions.
- ASAP and AfterTurn are server scheduling policies. Adapters supply native execution and correlated evidence; for example, the Codex adapter correlates turn targeting and user-item consumption when the actor uses native steering. The frontend displays projected agent transitions without owning dispatch or settlement.
- The local service lifecycle owns idle shutdown across all conversation actors for its state directory. Actors report settlement; the service coordinates attachment admission with the final shutdown decision and waits for actor cleanup before releasing the endpoint.
- The frontend releases state guards before external effects. Bounded workers progress native requests, events, and deadlines separately from terminal input and rendering. Local shell output remains frontend-ephemeral and never enters native prompts or history.

See [runtime and adapter contracts](specs/runtime-and-adapters.md), [interaction and session contracts](specs/interaction-and-sessions.md), and [presentation contracts](specs/presentation.md).

Desktop requests [temporary workspace allocation and deletion](specs/configuration-and-storage.md#desktop-state) through the storage worker. Storage owns the directory identity and exclusive cleanup; the service owns live work and releases settled temporary actors after detach. The desktop groups these saved conversations independently of project folders.

## Static desktop demo

The [static homepage](../website/src/main.tsx) hosts the demo, owns display preferences and provides installation instructions. The [browser replica](../website/replica/src/DesktopReplica.tsx) is an isolated presentation of the desktop mock, not a service client. At build time it consumes the desktop fixture, gallery, fonts, agent marks and theme presets. It renders its own controls and simulates replies in component-local memory. No native workspace, conversation storage or agent connection is available to it. See [preview and build](guides/development.md#static-desktop-demo).

## Desktop speech

Desktop owns microphone capture, the draft and a single background resource manager. Settings and the title bar consume its snapshots; neither owns a download. Local CPU inference runs in a separate, on-demand process built from the independent `tools/voice` workspace, not in the application or service. Cloud transcription needs no local engine. The helper receives a model path, a length-prefixed UTF-8 prompt and length-prefixed mono 16 kHz float32 audio frames (little-endian u32 byte counts). It returns one JSON string per audio frame on stdout. A recording owns the child and its pipes. Neither recordings nor provisional text enter application history.

## Bridge

`bridge/` is the authoritative Node.js DSH plugin. It composes host services, owns socket/session lifecycles, projects bounded history, and routes client controls. `index.js` is composition and socket wiring; domain behavior stays in focused modules. The package copied into `crates/e-server/assets/bridge` is generated from this directory.

The hand-written DSH wire authority is `bridge/protocol-contract.json`. [Wire protocol](specs/wire-protocol.md), fixtures, package metadata, and adapter constants are derived from it. The bridge reports host evidence for shared input; the server owns the binding-scoped delivery ledger and decides whether to permit another send.

See [bridge contracts](specs/dsh-bridge.md).

## State and effects

The session service owns immutable tool preview files and the SQLite links from local conversation history. The `e-runtime` snapshot module validates opaque IDs and reads within the selected state root. Native frontends resolve previews locally on demand; the IPC stream, replay buffer and model handoff do not transport snapshot bodies. Separately, both frontends use the bounded local file reader in `e-runtime` for transcript images. Desktop owns the temporary live read gallery, its decoding, clipboard and viewer; no gallery data enters history.

Frontend semantic state is provider-neutral. Presentation caches and reveal progress are derived state. The application owns frontend filesystem, local process and clipboard effects, including scratch workspace allocation, Markdown link opening and the registry of Herdr editor panes it creates. The frontend owns displayed link hit regions and gesture arbitration; neither local file routing nor editor sessions depend on an attached backend. Adapters own native transport, lifecycle, credentials and provider persistence.

New conversations remain in memory until activation reserves application state. A reservation is not itself a saved transcript. Execution-history records are normalized before entering shared code and exclude model text, file contents, patches, and raw unknown payloads. Separately, the application captures live semantic transcript records in a private SQLite store. The application can reopen those records by e ID or publish a bounded, readable index and part. The shared frontend keeps its composer checkpoints in a separate same-user store scoped to the explicit client identity and e ID; the server does not receive them. Binding commits can add centered notices to the local transcript; they are not native events or exportable history. Local history operations do not export or resume a native branch. The switch path publishes a bounded application history reference and delivers it on the next ordinary prompt. The terminal and desktop own clipboard access and use `e-runtime::temp_paste` on background workers to write long pastes and PNGs into the system temporary directory. The terminal inserts paths as editable text. Desktop keeps [indexed file references](specs/interaction-and-sessions.md#desktop-attachments) in the draft and submits a text mapping, not file bodies. Legacy file chips still reference immutable files in the conversation store; offline recovery verifies them.

The shared actor accepts background commands and independent session launches from interactive Pi and Codex. Commands share the durable session callback queue and the task strip with delegation, not its child conversations or capacity. Pi executes through the native nested Bash tool; the confirmed full-access Codex path uses a server-owned process tree. Independent launches enter the normal session registry and submission queue without creating a background task. Startup acknowledgment ends the relationship with the creator.

`e-server` provides the headless delegation coordinator, SQLite task ledger, binding-scoped bridge, child workers, and result-delivery tracking. Pi and Codex parents can launch fresh Pi, Codex and Antigravity children via managed tools or manual `/delegate` on the current binding. Codex and experimental Antigravity and DSH ACP parents use binding-scoped MCP endpoints; Pi uses a binding-scoped companion endpoint and model alias snapshot. The service fixes managed target eligibility per binding for tool registration, capability reporting and admission. Only the Windows DSH ACP experiment adds DSH to managed targets. The actor keeps qualified child decisions across frontend disconnects and offers results on the idle owning binding. Pi acknowledges custom follow-ups through the companion; MCP parents confirm delivery through the correlated follow-up turn. Admission links each child to a separate application transcript that can be read without resuming it. The ledger separates child outcome, binding-scoped delivery and explicit recovery dismissal. It is inspectable without starting a backend. The actor projects live child status to the frontend for the composer task strip, independently of result delivery and without persisting labels. Successful child completions can carry a bounded first-line preview in the settlement update. The frontend projects it into the live transcript; it does not become a stored parent record.

A terminal workspace can own two independent IPC subscriptions. Focus, split layout, and startup drafts belong to the frontend; closing a pane detaches that subscription without transferring or stopping accepted work. The server owns conversation identity and atomic application-history prefixes for branches. Native histories and conversation leases remain server-owned.

The session actor owns shared Pi resource controls and prompt Records. Typed compaction and reload operations, skills, extension commands, macros and temporary model/effort routes hold dependent work through correlated adapter state confirmation and worker settlement. Temporary Record baselines and restoration remain server-owned across frontend disconnects; direct commands retain their own native route effects. The frontend expands macros once and captures overrides without running a local native queue; it projects the server barrier instead of speculating that a command started. Pure Record route validation belongs to `e-runtime`.

The shared MCP panel uses the current Pi or Codex binding. Backend adapters own MCP configuration, discovery and native connections. The actor fences MCP operations and routes private results to the requesting controller without putting them in the shared transcript or replay.

Compaction selection uses one user-wide route file shared by the Pi adapter and DSH bridge; each compaction captures the latest route, independently of session cwd. Its headless route schema belongs to `e-runtime`; native compaction reads and writes remain adapter-owned.

See [configuration and storage contracts](specs/configuration-and-storage.md).

## Repository operations

Generation and verification entry points live in `tools/`. Build, deployment, testing, troubleshooting, key mapping, performance, and demo-recording procedures live in `doco/guides/`; they explain workflows without duplicating architecture or contracts.

Doco owns all detailed project documentation and managed change packages, with one [documentation index](README.md). `readme/` contains only README assets and translations; obsolete documents are deleted rather than archived in the working tree. Document ownership is defined by [ADR-0001](decisions/0001-document-ownership.md).
