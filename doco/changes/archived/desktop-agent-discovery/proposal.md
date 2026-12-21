<!-- doco:lifecycle v=1 created-at=2026-12-16T12:01:27Z completed-at=2026-12-21T07:24:51Z archived-at=2026-12-21T07:25:27Z -->
# desktop-agent-discovery

## Purpose
An enabled agent without a saved directory disappears from Desktop's Providers list. Claude Code and Cursor normally start in this state, hiding their only usable route.

## Scope and acceptance
Experiment with bounded metadata discovery for Claude Code and Cursor on Desktop startup and registration. Never send a prompt, start an ACP conversation, log in or grant trust. Keep each registered agent visible through loading, refresh and failure. Offer native routing without exact models, preserve saved models on failure, retry up to three times and allow manual retry. Check actual native output, catalog validation and picker behavior. Leave terminal discovery, DSH's native-only route, live route confirmation and storage format unchanged.

## Result
Delivered bounded Desktop discovery for Claude Code and Cursor, with native routing when metadata is unavailable, retention of saved catalogs and manual retry. An isolated run against the installed CLIs confirmed one Claude identity and 382 Cursor model IDs without sending a prompt or trust decision. The Windows picker showed saved and fresh-state fallbacks with invalid launchers; a CLI fixture confirmed bounded automatic retries and manual recovery. The paired Desktop/service build and scoped tests passed.
