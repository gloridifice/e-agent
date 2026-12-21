<!-- doco:lifecycle v=1 created-at=2026-12-18T02:56:14Z completed-at=2026-12-18T04:15:53Z archived-at=2026-12-21T07:28:20Z -->
# Manage prompt injection across native sessions

## Purpose

Application instructions are assembled in several backend launch paths. Desktop image and chart guidance share one server string, and Codex gets instructions for a background command only Pi provides. Users cannot set shared or frontend-specific defaults without repeating them in ordinary messages. Make guidance depend on the actual capabilities and saved preferences of a session, without interrupting work when those preferences change.

## Scope and acceptance

- Give the server and each native frontend independent declarative prompt providers. Compose one ordered, validated snapshot per interactive agent binding. Do not register providers on each send. Preserve the existing native delivery channels, including per-turn transmission where required.
- Support **three independent texts**. The server registers common text editable from both clients. Desktop registers Desktop text; the terminal registers TUI text. An eligible parent gets common text followed by at most its own frontend text, never the other client's. Neither observers nor managed children inherit a controller's private guidance.
- Add Desktop Settings → 提示词注入管理 (Prompt Injection). Provide common and Desktop multiline editors, a master switch, delegation, background tools and chart switches, and one explicit Save. Preserve drafts on failure. Let users inspect built-in guidance without editing templates. Default to enabled guidance and empty custom texts.
- Add terminal <code>/customprompt &lt;text&gt;</code> to replace the common text and <code>/customprompt --tui &lt;text&gt;</code> to replace only TUI text. These are configuration actions, not agent input. A successful write must survive restart without overwriting another scope.
- A changed save does not restart an agent. Existing turns, tasks and callbacks finish on the old snapshot. At the next eligible ordinary dispatch, replace a stale binding once with the latest configuration, preserve the conversation and send the queued request once. Show one local update notice after successful refresh. Never send through stale guidance after a failed refresh. Do not persist dirty state, generations or snapshots.
- Startup, history reactivation and agent switches compose current guidance directly. Unchanged saves, ordinary clean sends, model selection, viewing history and reconnect alone cause no extra launch. A frontend-only edit must not restart the other frontend's agents.

This changes the native session IPC, configuration, scheduling and user interaction contracts. It does not change tool availability, permissions, history trust rules, managed child isolation or the DSH WebSocket protocol. SVG guidance, its switch and rendering, arbitrary template editing, project overrides and live mutation of a running agent's instructions are out of scope.

## Result
Implemented scoped parent guidance, explicit Desktop saves and terminal commands. Ordinary dispatch refreshes stale bindings after outstanding work settles. The service preserves the submitting scope across takeover and rejects stale or failed preparations without sending. The WebSocket bridge remains unchanged.

Verified with isolated real Pi and Codex sessions, native protocol fixtures, hidden Desktop sessions, scoped tests, workspace formatting and Clippy. Real inference covered the TUI path; Desktop interactions and fault cases used fixtures.
