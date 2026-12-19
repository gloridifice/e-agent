---
name: desktop-hidden-test
description: Verify the native e-desktop UI on Windows with hidden --mock or --fixture sessions. Use for visual acceptance, screenshots, keyboard and pointer interactions, and layout regressions while the user keeps working.
---

# Hidden desktop acceptance

Use an interactive Windows session with DirectX. Run from the repository root. Build the binary under test with `cargo build --locked -p e-desktop --bin e-desktop`. Initialize `vendor/yummy-gpui` first if missing. No server, provider login or live conversation is needed.

## Keep one process per scenario

In a persistent Node REPL, use the [launcher](scripts/desktop.mjs). It spawns `e-desktop.exe --hidden --mock` with private pipes and verifies the ready event against the child PID.

```js
const { launch } = await import('./.agents/skills/desktop-hidden-test/scripts/desktop.mjs')
const desk = await launch()
nodeRepl.write(desk.ready)
await nodeRepl.emitImage(await desk.shot(300))
```

For a custom fixture, use `await launch({ fixture: 'path/to/scenario.json' })`. This runs `e-desktop.exe --hidden --fixture FILE`. Start from [demo.json](../../../crates/e-desktop/src/demo.json) and give each session a unique ID. Set `exe` to select a different build. Set `stateDir` and `cwd` to use explicit disposable layout and workspace directories; set an absolute `EAGENT_CONFIG_DIR` in the launcher process to isolate shared configuration. Relative paths resolve from the repository root.

Inspect the first PNG. Send one command at a time. Use pixel coordinates in the **original PNG**, measured from the top left. If the viewer scaled the image, map coordinates back to its full size. The desktop handles DPI conversion. After a resize, use the returned dimensions and take a new screenshot.

```js
await desk.send({ op: 'key', key: 'ctrl-k' })
await desk.send({ op: 'text', text: '表格' })
await nodeRepl.emitImage(await desk.shot(250))
```

In the bundled mock, verify that search contains the query and the sidebar shows the matching conversation. Check the requested feature the same way. A successful reply confirms dispatch. Verify the expected visual change in a fresh frame. Use `shot(ms)` to advance animations before capture. For asynchronous results, retry a bounded number of times and report any timeout.

For a pointer check, pick a target from the image and substitute its center for `x` and `y` in `await desk.send({ op: 'click', x, y })`. Inspect a new frame after each change. See the [hidden fixture guide](../../../doco/guides/development.md#hidden-windows-fixtures) for hover, drag, scroll, resize and modified clicks. Use its PowerShell pipeline if no persistent REPL is available.

## Replay and inspect a sequence

For the [Preview privacy and sidebar scenarios](../../../doco/guides/development.md#hidden-windows-fixtures), run `node .agents/skills/desktop-hidden-test/scripts/scenarios.mjs` with FFmpeg on PATH. Inspect the numbered PNGs against the guide. If the layout changes, measure targets in the original frames before updating the replay.

`desk.steps(commands, waitMs)` yields the initial PNG, then one PNG after each command. It waits 350 ms per frame by default. Use it once you have located the targets in the full-size image. The optional `preview` helper uses FFmpeg on PATH to crop `[x, y, width, height]` in original pixels and then shrink to a maximum width. It leaves the input buffer and input coordinates unchanged. Full frames need no FFmpeg.

```js
const { preview } = await import('./.agents/skills/desktop-hidden-test/scripts/desktop.mjs')
for await (const frame of desk.steps([{ op: 'key', key: 'ctrl-k' }, { op: 'text', text: '表格' }])) {
  await nodeRepl.emitImage(preview(frame, { crop: [0, 0, 420, 600], width: 320 }))
}
```

## Finish and report

Check `await desk.send({ op: 'status' })` after the interaction. Confirm the PID still matches `desk.ready.pid` and `hidden` is true. The client checks its own visibility, native focus and mouse capture. A status reply describes that instant.

Run `await desk.close()` even after a failed check. In a single script use `try` and `finally`. The helper consumes and removes each temporary PNG. To retain evidence, save the buffer returned by `shot()` to an intended artifact path. Report the fixture, actual dimensions, steps, observed result and any unverified behavior.

Keep all input and capture on this child's pipes. Avoid Cutty capture, window activation, desktop automation, system key injection and the user's clipboard. Hidden mode uses a private clipboard and a fresh temporary layout by default. Native dialogs, real IME composition and OS focus behavior need separate visible testing. Fixture terminals can run real local commands. Open one only for an intended terminal test.

When changing hidden mode itself, run `cargo test --locked -p e-desktop --test hidden -- --include-ignored` on Windows to exercise both launch modes, PNG readback, error recovery and shutdown.
