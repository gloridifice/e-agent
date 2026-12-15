# Implementation design

## Baseline and goals

Base `cd067a6`: `e-runtime::BackendId` and same-user `AttachTarget` identify four backends. `e-server::shared_session::{activation,actor}` owns native binding commits, route policy, scheduling and durable recovery; `LiveTranscript` correlates prompt dispatch/echo/settlement. Pi, Codex and Antigravity qualify for fresh handoffs. DSH keeps its separate wire and delivery semantics. The active shared-session and detached-catalog changes do not authorize a new queue or a competing catalog store.

## Overall approach

Use the first-party Claude Code binary, not a local HTTP client. Both [headless CLI](https://code.claude.com/docs/en/headless) and the [CLI reference](https://code.claude.com/docs/en/cli-reference) document stream-json. The official [@anthropic-ai/claude-agent-sdk](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk) 0.3.341 distribution defines the JSONL control types and uses `--permission-prompt-tool=stdio`. A private isolated probe of Claude Code 2.1.185 confirmed initialize/ready, `get_context_usage.model`, native session UUID, user UUID replay and structured authentication error. This is version-sensitive; unqualified binaries fail closed. Zed's deprecated package 0.23.1 pulls Claude Agent SDK 0.2.83; the renamed ACP package 0.117.1 pulls SDK 0.3.341 plus its native binary and includes permission, auth and project discovery/control paths outside this backend's needs. Direct JSONL avoids the additional launcher and policy layers, not a claim that Claude Code natively supports ACP.

## APIs and data model

`backends::claude` owns executable resolution, launch flags, protocol, evidence, tool normalization and diagnostics. It shares only the provider-neutral OS process guard factored out of `native_acp`; JSON-RPC is not used. Preserve acyclic checks and allow only this new leaf plus existing ACP dependencies. Runtime uses `RuntimeFactory`, bounded `RuntimeHandle`, `OperationId` and semantic events. Single sequential driver, external shutdown branch, bounded JSONL reads and writes, deadlines for initialization, write and interrupt, finite outstanding identities. Stderr is discarded, never scraped or exposed. Failures close the owned process tree; inability to confirm cleanup remains distinct from an ordinary native error.

## Algorithms and rules

Launch with a random native session UUID, safe mode, user-only setting source, default native permission mode, no native persistence, no slash commands, strict empty MCP and an explicit foreground-only tool list. No permissions override or skip flags; safe mode excludes project-defined settings, hooks and MCP instead of opting untrusted workspace features into the noninteractive CLI. Keep native auth and inherited gateway/model environment, and managed policy. Known built-ins are Read, Glob, Grep, Edit, Write; do not enable Bash, Agent, MCP, remote or detached work. Treat unsupported controls as denied, never interpreted as an approval. Only review exact complete supported operands, no allow rules, permission updates or capacity expansion.

Wait for `initialize` success and idle evidence before publishing Ready/Attached. Capture native model from the idle context response; normalize actionable confirmed model identifiers only. Do not start a detached catalog process or infer a catalog from official model names. A route is exact only with provider `claude`, a valid identifier, no effort, an advertised or previously confirmed identifier, and exact matching confirmed native selection before any prompt. Capture/configure the binding route via native startup or an idle `set_model` + `get_context_usage` fence; no automatic fallback. Do not write unverified routes to last-used storage.

`shared_session::claude` validates workspace, readiness, route and current watermark, creates the existing bounded handoff reference, commits fresh with no continuation, and never starts another binding on attach/list. Use the existing ordinary scheduler and delivery ledger; no steering and no child target. On active interrupt, require owned native interrupt acknowledgment and terminal/idle evidence or fail with uncertainty and retire the owned process; not proof of undo. Ack user ingestion only on exact replay UUID, session and wire text, not on stdin success. Match tool calls to result IDs and project semantic display only; no raw tool results, OAuth URLs, input diagnostics or reasoning. Do not finalize a partial interrupted stream as a completed answer. A native error or premature exit is not success; ambiguity holds dependent sends and invokes existing explicit fresh recovery without replay.

Add canonical `BackendId::Claude`, symbolic selection and `AttachTarget::NewClaude`. Terminal uses `e claude`, optional absolute executable and cwd. Desktop discovery and dispatch use the current service projection; no local worker or startup probes for Claude. Shared model preferences retain exact backend identity. Bump unreleased IPC 34 to 35 and schema 17 to 18; rebuild the catalog table preserving contents, checks, and both reserved names `claude` and `cursor`. Only implemented enum values are routable. Keep earlier migrations and read-only inspection. No Bridge protocol changes.

## Fixed decisions and discretion

Transport, policy, evidence and persistence boundaries above are fixed. Module/file splits, local helpers and fixture implementation may vary.

## Verification and documentation impact

See [target contract and scenarios](specs/native-claude.md). Current architecture and the runtime, interaction and storage contracts need scoped updates. Run real service framing tests with a deterministic native CLI peer, official CLI loopback acceptance with isolated state, and separate authenticated acceptance only when explicitly authorized. Run focused frontend and migration tests, unchanged architecture cycle detection, formatting, Clippy and Doco checks. No unresolved design decision; first-party account evidence may be unavailable without authorization.
