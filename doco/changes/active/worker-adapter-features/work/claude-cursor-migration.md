# Claude Code and Cursor — stage 2.3

**Adapter entry points implemented and exercised; service cutover pending.**
Both adapters have a staged path through the shared dispatch driver. The
production factories still use ordered ingress and do not emit operation batches.
The stage 1 transport gaps recorded in the first pass are resolved by the SDK
at `96634da3`; this slice did not change shared code.

## Adapter boundary

| | Implemented slots, in addition to Prompt and Interrupt | Transport and lifecycle |
| --- | --- | --- |
| Claude Code | ModelGet, ModelSet, Ping, DecideApproval | The startup transport hands the driver its real stdin, existing decoded stream and process cleanup. Exact UUID, native session and text establish admission. Result, tool closure and (2.1.330/2.1.354) the matching command lifecycle establish settlement. A stop targets the only possibly written prompt, even before replay; its native ACK alone is not settlement. Replay clears the admission clock; partial lifecycle evidence and disabled-tool observations retain their own deadlines. Display refresh does not extend them. |
| Cursor | ModelGet, ModelSet, DecideApproval | ACP `into_live` preserves the existing reader buffer and next outbound ID. Cleanup owns the process, pumps and private profile. The one trusted retry remains outside dispatch; the retained proof rechecks the workspace and launcher before the first input. The exact foreground ACP reply must agree with settled tracked work. A definitive native rejection can close a pre-admission prompt; an unconfirmed cancellation cannot. A request diagnostic is not an answer or an admission receipt. |

Each immutable manifest explicitly declines every other slot. Model and turn
reducers use separate mutable domains. A live selection retains its mutation
lease through all setters and readback: Claude quarantines its private
user-shaped setter notice and checks applied settings (or the older qualified
model read); Cursor checks the owned setter response rather than an unsolicited
catalog. A partial change without authoritative readback retires the binding
instead of accepting another prompt under an unverified route. No route controls
or reverse answers use a second reader or writer.

## Decisions and trust

- Stage 3 supplies **live** broker decisions for approved scopes, not a launch
  permission cache. An adapter publishes the qualified pending identity; it does
  not issue its own allow witness. The broker must cover newly opened and
  still-valid outstanding reviews after a level change, including while
  detached, and revoke uncommitted answers on invalidation. `ReplyWritten` is
  a local flush disposition, not a receipt for native tool execution or prompt
  settlement.
- Cursor's `CurrentRequestOnly` marks exact, eligible callbacks that lack a
  reliable complete human review. Full access can choose the unique `allow_once`
  for those callbacks, including unknown tools and conflicting overlapping
  announcement evidence. Automatic and Manual must not turn incomplete or
  conflicting evidence into human approval. A conflicting update replaces the
  old visible key without answering its native callback. Consent/auth, foreign
  sessions, closed tools and ambiguous or persistent-only choices are not
  grants. Filesystem and other unsupported reverse methods receive errors, even
  during model selection. Workspace trust is independent.
- Claude requires live tool ID, name and arguments (normalizing Write/Edit
  paths for comparison only), then returns the original `updatedInput`, with
  no persistent permission change. Unknown tools, paths outside the launch
  directory and a tool belonging to an owned native child remain eligible.
  `AskUserQuestion` is not tool permission. Restricted launches still enforce
  their initialized tool inventory. Neither adapter becomes an application
  child target.

## Verification on Windows

Run from the workspace with `--locked -j4`:

- `cargo test -p e-agent --no-default-features --test claude_native -- --dispatch`:
  new driver with a real stdio peer. The peer withholds a setter ACK until it
  receives the reverse denial, injects a private setter replay and unrelated and
  duplicate responses, and verifies the exact selector and effort. A competing
  input is refused without writing. The peer verifies one unchanged one-time
  answer for an unfamiliar tool in an owned native child and a denial for a
  question. Input is held until lifecycle, in either result/lifecycle order;
  missing lifecycle, foreign UUID and open-tool result retire without replay.
  Pre-replay stop requires both the native result and the exact ACK. A bad
  effort after a successful model change does not admit an input.
- `cargo test -p e-adapter-cursor --test dispatch_native`: new driver over actual
  ACP process pipes. The peer verifies the one qualified trusted retry, refuses
  a replaced launcher, and withholds route readback until it receives the method
  error for a reverse call with the same ID as the outgoing setter. Exact
  one-time opaque approval and consent denial, an in-flight route refusal, a
  definitive rejected prompt, cancellation with a pending permission and a
  subsequent send are observed on the wire. An unsolicited correct effort
  cannot rescue a wrong owned readback. Tests count the prompts, assert review
  withdrawal before cancellation settlement and do not grant permanent policy.
- `claude_native --dispatch-real <native 2.1.185 executable>`: installed CLI on
  the new path in an isolated home and a loopback Anthropic Messages fixture.
  A keyed answer caused the actual native one-time file write; the native route
  changed, interruption settled, and a later send succeeded. The gateway saw
  exactly the four expected requests. No hosted inference or credentials.
- `dispatch_native --native-unauthenticated <official Cursor launcher>`:
  Cursor `2026.12.15-99da7c2` rejected an isolated signed-out startup without
  login, trust or a prompt. This tests the new entry's startup and cleanup,
  not live ACP dispatch on an authenticated installed CLI.
- `claude_native` and `cargo test -p e-agent --no-default-features --test cursor_native`:
  the existing IPC suites still pass with legacy factories. They separately
  exercise launch profiles, managed MCP boundaries, controller/trust invalidation,
  Full-access broker reevaluation and shared history/recovery. They do not prove
  those actor paths on the new driver.
- Workspace formatting, `git diff --check`, adapter-scoped Clippy and
  `doco check worker-adapter-features` passed. Clippy reported baseline warnings;
  Doco lists the still-active tasks.

The fixture proves the SDK-version lifecycle/readback cases, not an installed
2.1.197, 2.1.330 or 2.1.354 executable. No signed-in native Cursor route or tool
approval, stage 3 IPC/path migration (including managed parents and side work),
frontend QA or A20 comparison has been qualified here. The staged tests cover
adapter-boundary parts of L1–L3, U1–U2, S13, S15, S19 and S20; S03's queue and
transcript consequences still need the integrated actor. The live contract and
`tasks.md` remain unchanged in this slice.

## Stage 3 cutover

1. Claude: switch direct factory calls and the managed-parent path to
   `ClaudeFactory::open_dispatch` / `open_dispatch_with_parent`. Cursor: switch
   `open` / `open_with_parent` callers to `open_dispatch` /
   `open_dispatch_with_parent`, retaining the out-of-band `Retry` / `TrustProof`
   authorization and the actor's first-dispatch revalidation. The validated
   startup/registration code is common to both lanes. Switch only when all
   corresponding parent, handoff and side consumers reduce `Operations`.
2. Reduce each batch in sequence before admitting more work. Use the worker's
   reserved ordinary attempt and run epoch; send `Target::Prompt` for an exact
   pre-admission stop or `Target::Run` for the admitted turn. Dispatch/running
   projections are not admission. Ordinary prompts use binding-owned ingress,
   without a decision or control witness. Confirm route work only on the keyed
   `RouteConfirmed`, not its accompanying catalog. A failed or uncertain answer
   does not reject the original prompt. A `ReplyWritten` retires only that
   decision. Native settlement can reach the reader before that local flush
   disposition; account for both before dispatching dependent work. Retire the
   stopped run's review keys on stop and cleanup, including those whose native
   callback was superseded while a denial was queued.
3. Use the same `DecideApproval` command for explicit and broker decisions, with
   `Scope::Decision` bound to the exact owning attempt, `DecisionKind::Tool`,
   request ID and revocable witness. Preserve Full-only versus manual review,
   controller and launch-policy fences. Do not issue a support probe, duplicate
   native operation, or new caller-side interpreter for native tool inputs.
4. Remove the legacy Claude `serve`/exclusive live exchange path and Cursor
   `Session::events`/exclusive live exchange path in the same cutover. Keep the
   startup and detached metadata exchanges and shared protocol reducers. Then
   rerun integrated L1–L3, U1–U2, S03, S13 and S19 with the actor and update the
   current contracts for delivered behavior only.
