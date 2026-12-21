<!-- doco:lifecycle v=1 created-at=2026-12-14T15:48:46Z completed-at=2026-12-21T07:24:50Z archived-at=2026-12-21T07:25:11Z -->
# conversation-titles-and-dictation

## Purpose
Make conversations recognizable as their subject evolves. Let Desktop users dictate editable prompts without changing the agent conversation.

## Scope and acceptance
Generate a short application title on first send and each successful compaction from bounded text using the current backend, without tools, replay or blocking normal work. Preserve the title on failure. Persist manual overrides until restored. Synchronize Desktop, terminal and history and animate title changes. Never rename native sessions.

Desktop supports optional hold Space, configurable window shortcut and mic button. Guide unconfigured users to local model downloads or an OpenAI-compatible service. Offer vocabulary and opt-in current-model cleanup. Insert at the cursor, never submit automatically or save recordings. No terminal dictation or global shortcut. Keep capture independent of focus. Finish for the original composer on a chat switch or interruption without delaying the next chat's recording. Preserve edits and recover available text unless explicitly cancelled.

Bundle both CPU helpers with Windows Desktop and download only the selected model data. Offer Whisper, SenseVoice and Cloud API through one selector. Manage one background download with progress, speed warnings, pause/resume across exit, verified cleanup on cancellation and title-bar navigation. Verify helpers against the packaged client, update them with Desktop and support model mirrors and removal. GPU acceleration is out of scope.

## Result
Delivered application titles with durable manual overrides and backend-qualified automatic updates, plus Desktop dictation with local CPU helpers, managed model downloads, a cloud option and editable draft insertion. Scoped Desktop tests passed. A hidden Windows fixture verified editing during capture, insertion at the moved caret, switching chats and reopening the original draft. Real microphone capture, hardware loss, native deactivation, IME, live provider behavior and signed-install validation were not verified.
