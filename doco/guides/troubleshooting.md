# Troubleshooting

> Status: Current
> Authority: Operational diagnosis entry points. Architecture and exact behavior remain governed by the linked current documents, source, and tests.

## Windows desktop panic reports

Desktop records Rust panics before unwinding, including caught panics. Look in `logs/desktop-panic-*.log` under the active state root: normally `%LOCALAPPDATA%\e-agent`, `%LOCALAPPDATA%\e-agent-dev\state` for Cargo builds, or `data\state` for isolated portable storage. An explicit `--state-dir` takes precedence. Reports are local; review panic text and paths for sensitive information before sharing. Match the timestamp and PID with Windows Application events. Native exceptions, abrupt termination and inaccessible storage can leave no report.

The report includes the panic location, thread, full captured stack and executable identity without requiring `RUST_BACKTRACE`. For unresolved Windows frames, use the matching executable and PDB archived by the local packager under `target/packages/symbols/<image_sha256>/`. For return addresses inside the executable, subtract `image_base` and one byte, then pass the hexadecimal offset to `llvm-symbolizer --relative-address --obj=<path-to-e-desktop.exe>`. Never use a different build's PDB just because the version matches.

## The frontend reconnects but input remains unsettled

Run `e history pending <conversation-id>` from another terminal. If the session uses `--state-dir`, pass the same absolute path before `history`. The command reads the delivery ledger without taking control. `Uncertain` means native admission could not be confirmed; `Accepted` without settlement means the input was admitted but its completion is unknown. Reconnecting restores the recorded state, not proof that an interrupted native process finished. Do not repeat the prompt or remove the lock file to clear the warning.

If the worker failed, check for any effects of the interrupted work, then send a new ordinary message in the same e conversation. This starts a fresh native session with the existing history and resumes unsent queued work. No recovery confirmation is needed, even if cleanup was not verified. Previous work may still have effects. The failed input is not resent. A still-running worker or a lost frontend connection alone does not qualify for recovery.

## A workspace Bot cannot continue an assignment

Check the existing task card before repeating any request. A successful status lookup does not prove permission to append work. Opening an unattended target to view progress preserves eligible follow-ups, but manual work, a takeover or stop can block them. A brief automatic reconnect can restore coordination on the same run; opening a fresh tab cannot restore a revoked grant.

The service writes best-effort diagnostics under the active state root in `logs/bot-coordination.log` with one bounded previous file. Compare Unix milliseconds, service-local actor number, generation, binding epoch, operation and admission status. `controller_queue_full` and `controller_channel_closed` distinguish delivery failures. `bot_admission_pending` or `bot_reconnecting` followed by `ready` means a held call passed the gate, not that work completed. `bot_grant_revoked` or a target control refusal is not a model outage. Verify dispatch and delivery records separately. Missing log lines do not prove non-delivery.

A queued follow-up shares the assignment. Its predecessor does not wake the Bot separately. Check exact task status for `prior_success` and compare its dispatch ID with the request in question. For new assignments, `uncertain` with `delivered: true` means the Bot's native input accepted a warning, not that the task succeeded. Do not replay the input. An older retired offer or a task abandoned at restart does not generate a new warning.

For native worker failures, check `logs/native-dispatch.log` and its bounded `native-dispatch.previous.log` under the same state root. Match the assignment or managed child task ID when present, then PID, binding instance and epoch. Operation and run numbers are local to the worker, not database IDs. The timestamp is Unix milliseconds; `-` means unavailable. The stage describes the first observed fault, not proof of a tool's effects. Logging can drop records under pressure or on exit.

## A model is listed by the native CLI but Desktop cannot select it

Refresh the agent in Desktop before changing credentials. Cursor uses the ACP catalog, not the combined aliases printed by `--list-models`. If a saved route or mark uses `gpt-6-luna-none`, reselect `gpt-6-luna`, set the reasoning level to `none`, and update the mark or startup default. Leaving effort unset uses native settings; it does not mean `none`.

Claude Code can show several role labels for one resolved model. Desktop lists that identity once and keeps distinct context variants such as `[1m]`. If discovery reports an unsupported CLI, check which executable Desktop resolves and compare its version with the [qualified releases](../specs/runtime-and-adapters.md#claude-code-native-binding). To diagnose a version or mapping change without a conversation prompt, run the [model compatibility check](testing.md#model-compatibility).

## DSH refuses to start or stop

Make sure the service can find a compatible CLI with the `acp` profile; see [DSH ACP installation](dsh-integration.md). If startup fails after a send is accepted, inspect the failed submission before sending a new prompt. The service does not retry it.

If the service cannot verify DSH cleanup, it holds the conversation. Check for outstanding native work in the original workspace before starting another conversation. An idle window or vanished launcher does not establish that detached work stopped.

## Image captions appear but thumbnails are blank

Image display is experimental and off by default. If you enabled it, a multiplexer can answer the graphics probe even when the outer terminal does not display the pixels. Compare the same image outside the multiplexer. To hide images and their captions, turn off **Show Images (Experimental)** in `/settings` and restart `e`. To keep textual captions but suppress terminal graphics for one launch, set `$env:EAGENT_DISABLE_GRAPHICS='1'` in PowerShell before starting `e` (on Unix: `EAGENT_DISABLE_GRAPHICS=1 e`).

## Inline images leave rows of `A` or other Base64 text on Windows

If this happens inside Herdr, open `e` directly in the same Rio terminal and display the same images. If direct rendering is clean, use that route for image-heavy sessions. A console query during a graphics upload can interrupt the Kitty escape sequence and expose the remaining data as text. Moving an already visible image does not require `e` to upload it again, but the outer terminal still has to handle initial uploads and host repaints.

[Rio issue #2074](https://github.com/raphamorim/rio/issues/2074) reports this with Rio 0.5.32 and its bundled ConPTY. When comparing installations, check the ConPTY version **used by the outer terminal**, not only the copy shipped with Herdr. See also the [ConPTY reproducer](https://github.com/microsoft/terminal/issues/19621).

## Startup is unexpectedly slow

Enable per-stage startup timing:

```powershell
$env:EAGENT_TIMING='1'
e --agent dsh
```

Use [session diagnostics and the performance workloads](performance.md) to isolate attachment, native startup and frame costs. Use comparable current workloads rather than treating measurements from an older revision as current targets.
