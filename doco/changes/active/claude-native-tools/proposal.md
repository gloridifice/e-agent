<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-23T05:54:58Z completed-at=- archived-at=- -->
# claude-native-tools

## Purpose
Claude's fixed five-tool profile rejects ordinary native tool requests before the service can apply the conversation's permission level.

## Scope and acceptance
Expose native tools and configured MCP servers on ordinary Claude sessions alongside the application bridge. Route one-shot tool callbacks through the live broker so Full access accepts any tool and other levels retain review without restarting. Verify cross-directory search, arbitrary tools, coexistence with configured MCP and isolated discovery. Keep native policy, protocol identity, restricted execution and other adapters unchanged.

## Result
Pending — not completed.
