# Implementation design

## 1. Baseline and goals

At ee26e8f the shared Codex plan forces full access but delegation/child uses NativeDefault. Its worker declines overlapping reviews. Desktop removes decisions before sending. Shared history access uses the same approval presentation.

## 2. Overall approach

Use the existing actor request fence for settings edits. Read only the service's user config, not the workspace. Native adapters validate ownership and review contents. Only the server native path can apply automatic policy; never inspect a frontend label to infer permission.

## 3. APIs and data model

Add a boolean SetAutoApprove mutation, a locked ConfigEdit transaction for permissions.auto_approve and a shared read projection. Malformed or unavailable settings fail closed. A verified full-access Codex launch does not prove that native execution rules permit a command. Keep those commands native. Only Pi can execute an application background command through its nested tool. Read settings from the state root's live service and apply controller edits only on acknowledgment. Policy is not supplied by prompts, bridge calls or attachment parameters.

## 4. Algorithms and rules

Read launch policy on new bindings and check the current preference before new automatic decisions. Do not restart, replay or silently revoke existing native grants. Keep constrained children separate. Limit review queues and retire wire identities; publish one head at a time. An explicit answer targets only its displayed identity. Match local Codex environments to launch evidence. For DSH WebSocket, correlate each request to a live tool after admission and relay abort by request ID. Keep this untyped grant manual. Preserve unsent state and resynchronize unknown outcomes without retry. Propagate sanitized refusal notices independently of tool outcomes.

## 5. Fixed decisions and discretion

Only typed one-shot actions or turn grants qualify. Native trust, user questions, history access and recovery stay explicit. Do not enable a native bypass flag with no confirmation mechanism. Keep provider-specific parsing and refusal in the owning adapter. Rendering and localized labels are client-owned.

## 6. Verification and documentation impact

Use isolated native fixtures and scoped tests, hidden desktop, formatting, Clippy and Doco. Update architecture and current configuration, runtime, interaction and presentation contracts. Independent acceptance remains separate.
