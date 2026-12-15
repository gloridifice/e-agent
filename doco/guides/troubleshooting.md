# Troubleshooting

> Status: Current
> Authority: Operational diagnosis entry points. Architecture and exact behavior remain governed by the linked current documents, source, and tests.

## Windows desktop panic reports

Desktop records Rust panics before unwinding, including caught panics. Look in `logs/desktop-panic-*.log` under the active state root: normally `%LOCALAPPDATA%\e-agent`, `%LOCALAPPDATA%\e-agent-dev\state` for Cargo builds, or `data\state` for isolated portable storage. An explicit `--state-dir` takes precedence. Reports are local; review panic text and paths for sensitive information before sharing. Match the timestamp and PID with Windows Application events. Native exceptions, abrupt termination and inaccessible storage can leave no report.

The report includes the panic location, thread, full captured stack and executable identity without requiring `RUST_BACKTRACE`. For unresolved Windows frames, use the matching executable and PDB archived by the local packager under `target/windows-pack/symbols/<image_sha256>/`. For return addresses inside the executable, subtract `image_base` and one byte, then pass the hexadecimal offset to `llvm-symbolizer --relative-address --obj=<path-to-e-desktop.exe>`. Never use a different build's PDB just because the version matches.

## The frontend reconnects but input remains unsettled

Run `e history pending <conversation-id>` from another terminal. If the session uses `--state-dir`, pass the same absolute path before `history`. The command reads the delivery ledger without taking control. `Uncertain` means native admission could not be confirmed; `Accepted` without settlement means the input was admitted but its completion is unknown. Reconnecting restores the recorded state, not proof that an interrupted native process finished. Do not repeat the prompt or remove the lock file to clear the warning.

If the Pi, Codex or Antigravity worker has failed, check for any effects of the interrupted work, then send a new ordinary message in the same e conversation. If prompted, press **Y** to start a fresh native session with the existing history and resume queued work. **N** or **Esc** keeps the draft and leaves the queue on hold. The failed input is not resent. A still-running worker or a lost frontend connection alone does not qualify for recovery.

## Bridge changes do not appear

A running DSH service does not reload a replaced bridge automatically. Use either the packaged `cargo install` + `e dsh setup` flow or the development mount flow, then restart DSH. See [DSH integration](dsh-integration.md).

If the route is still unavailable, inspect the selected profile and reinstall its plugin:

```powershell
dsh --profile e --dump-config | Select-String tui-bridge
dsh plugin --profile e install
```

Use the same profile name throughout the mount, install, inspection, and smoke-test commands.

## DSH mode refuses to start

On the first send from a detached DSH conversation, `e` validates `%DSH_HOME%\profiles\e\.dshe-setup.json` and the installed profile structure before service acquisition. Missing, stale, malformed, or damaged setup leaves the draft in place and produces guidance to run:

```powershell
e dsh setup
```

Restart DSH after repair. See [setup readiness](dsh-integration.md#setup-readiness) for the ownership model.

## Managed DSH service or lock is stuck

```powershell
e dsh clean
```

This force-stops only the project-managed DSH process recorded by the launcher and removes stale `%DSH_HOME%\e.lock` state. It does not stop a DSH service started outside the application.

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

Use `node tools/probe-startup.mjs` to isolate bridge attach and snapshot production. For snapshot capture, frame timing, Tracy, and interpretation guidance, follow the [performance measurement methodology](performance.md). Use comparable current workloads rather than treating measurements from an older revision as current targets.
