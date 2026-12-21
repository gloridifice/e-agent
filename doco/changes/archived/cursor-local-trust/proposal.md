<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-21T04:56:04Z completed-at=2026-12-21T08:05:36Z archived-at=2026-12-21T08:05:39Z -->
# Cursor trust for a locally selected workspace

## Purpose
A local user who selects a workspace and sends under Full access should not have to confirm the same directory again when Cursor starts.

## Scope and acceptance
After a verified Cursor challenge, allow one trusted retry for the same local controller, selected directory and ordinary submission under effective Full access. Verify single delivery. Retain private review for Automatic and Manual, saved conversations or service-created scratch directories, and changed ownership. Never extend automatic trust to visitors, background work, children, authentication or MCP configuration. Preserve target checks. Cursor can retain trust after a downgrade. Update runtime, interaction and admission contracts and exercise the service gate and a disposable native workspace.

## Result
Implemented the local Full access exception using the original controller generation and directory identity. A concrete directory passed when opening a local conversation includes the terminal's working directory. The service retains the original challenge, launch and dispatch checks.

Verification: `cargo test --locked --offline -p e-agent --no-default-features --test cursor_native` passed, including single dispatch, directory replacement before send, private review, takeover and refusal. Formatting and diff checks passed.

On Windows, installed Cursor 2026.12.15-99da7c2 in separate disposable directories showed Manual and Automatic reviews; Esc and Enter cancelled with zero runs. Full access proceeded without a review and a subsequent unflagged ACP session opened the directory. The hosted GPT-6 Luna request in another directory recorded one binding and one run but ended with uncertain consumption and no settled turn. This checks trust, not hosted completion or history tools. Native runs used the staged service before the final equivalent attach-match refactor; the service suite ran on the final source.
