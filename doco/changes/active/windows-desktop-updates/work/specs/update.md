# Windows update acceptance scenarios

These are planned changes to the [shared service](../../../../../specs/runtime-and-adapters.md#shared-session-ipc), [desktop](../../../../../specs/presentation.md#native-desktop-workspace) and [session](../../../../../specs/interaction-and-sessions.md) contracts.

## Distribution

On Windows, programs run from Cargo output use separate development settings, history and service identity in debug and release builds. Never offer managed updates to these builds. Normal Setup, Cargo-installed and unflagged ZIP programs share production defaults. Explicit root overrides take precedence. Update preparation must never stop work in a different state root.

On clean Windows x64, both packages run without elevation. Setup can upgrade and uninstall without deleting user data or unrelated PATH entries. Portable runs without registration. An opt-in portable data root survives update and remains isolated from the default service. An unsupported filesystem fails explicitly. CLI releases remain available.

## Revisions

From `(client, server) = (1,1)`, a desktop-only change yields `(2,1)` with byte-identical server. A subsequent server-only change yields `(2,2)` with byte-identical client. A shared IPC change yields `(3,3)`. Skipping from `(1,1)` to `(2,2)` requires full update. A mismatched running service cannot take the client-only path. Invalid signatures, downgrade attempts, archive tampering and interrupted downloads never reach ready state.

## Button and restart choice

Check in the background without interrupting typing. The first click beside Settings downloads the update. After verification only a second click opens the themed menu. Show version transition and release notes link. Cancel changes no work and keeps the verified package.

- Client only: “仅更新客户端，不会打断现有会话。” Actions: “取消”, “重启并更新”. The same server process and active turn survive a client restart; output during the gap appears once.
- Server change with active or pending work: show affected count and “我们会帮你中断和记录状态，重启后自动恢复工作。” Explain that choosing not to resume keeps work paused. Actions: “取消”, “重启自动恢复” (primary), “重启不恢复”.
- Server change without work: “取消”, “重启并更新”. If work arrives before preparation, require the three-way decision instead.

## Stop and recover

Exercise both choices with a foreground turn, detached work, child task, running tool and queued messages. No server shutdown or client restart occurs before every owner confirms interruption and the final checkpoint is durable. A second connected client blocks preparation. Races with new work, stalled interruption or failed checkpoint writes cannot bypass the barrier.

Resume restores eligible work and ordered queues without replaying completed actions. Pause preserves recoverable items without dispatch. Both restore drafts and layout. Idle conversations receive no instruction. Ambiguous side effects and stale prompts require user review. Crash before or after recovery dispatch cannot cause a second automatic attempt.

## Replacement failure

Simulate locked files, disk exhaustion, interrupted replacement, corrupt staging and failed target startup. Preserve user files, a recoverable program set and paused work. No unverified binary runs. Retry uses the recorded transaction, not a second concurrent installation.
