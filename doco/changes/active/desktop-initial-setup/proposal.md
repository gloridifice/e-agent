<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-18T05:39:34Z completed-at=- archived-at=- -->
# desktop-initial-setup

## Purpose
A new Desktop currently starts discovery for every built-in agent and opens a draft before the user can choose the local tools or display preferences. Provide a short, reversible setup flow before that work starts.

## Scope and acceptance
- Show a centered native four-step dialog on a fresh live desktop only. Existing desktop state and fixtures go straight to the workspace. Settings → General can reopen the dialog using the current preferences. Keep fixtures isolated.
- Use the system language (Chinese or English fallback), Ferra and Compact as fresh defaults. Provide immediate language and theme previews, examples of both activity modes, navigation, a summary and explicit finish. Skip accepts the initial defaults; cancel on reopen discards edits. An interrupted first run must not count as completed.
- Detect native launchers off the UI thread without running agents, checking login or installing anything. Use detection to seed only an unconfigured first run. Show status, retry and install links, preserve manual choices and allow zero enabled agents with guidance.
- Persist shared agent edits together without losing other settings or unknown agents. Apply registration and start background discovery after first-run confirmation. Avoid creating drafts for disabled agents. Report save failures and retain the setup for retry.
- Verify configuration behavior with scoped tests and exercise the native modal in hidden fixtures against the approved prototype. Update the desktop interaction, configuration and discovery contracts. No new TUI workflow, CLI installer, login flow or website changes.

## Result
Pending — not completed.
