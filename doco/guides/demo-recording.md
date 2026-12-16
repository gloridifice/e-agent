# Automated demo recording

## Windows desktop fixture

Use a primary display with at least 1920 × 1080 logical pixels (for example, 3840 × 2160 at 200% scaling), Python 3.11+, FFmpeg with `gfxcapture` and `libx264`, and `ffprobe`. From the repository root:

```powershell
cargo build --release --locked -p e-desktop
python -m pip install pillow pywin32
python tools/record-desktop/record.py --output desktop-demo.mp4
```

Leave the demo window untouched. The [recorder](../../tools/record-desktop/record.py) uses isolated settings and the Ferra theme. It shows charts, code, a formula, a diff and parallel tasks, then selects GPT-5.5 and sends a follow-up. The fixture simulates the reply locally. The script checks the silent 19.5-second 1080p60 H.264 clip before publishing and refuses to overwrite an existing file or publish a clip of 10,000,000 bytes or more.

Keep [the English fixture](../../tools/record-desktop/demo.en.json) in sync with [the bundled demo](../../crates/e-desktop/src/demo.json). The script compares structure and metadata before launch. After layout changes, check the sidebar rows, model picker and Send button: the script uses fixed logical coordinates.

## Pi terminal session

This Windows-first workflow drives a real Pi session in `e` with `tui-test` and exports an H.264 MP4 using FFmpeg. The default profile records two short conversations in sequence, waiting for the first answer to finish before submitting the second. It publishes only videos at or below 30 seconds. `--profile full` preserves the five-scene demonstration: a working answer and tool Preview, Reading, a saved model default effort, a letter-marked temporary model route, and native fork followed by the application resume picker. The recording uses an isolated synthetic Rust workspace and native session directory; it does not replay model output.

From the repository root, build both executables in release mode and install `tui-test`, FFmpeg/FFprobe, Node.js, and the official Pi runtime on `PATH`:

```powershell
cargo build --release -p e-agent --bins
node tools/record-demo.mjs --eagent target/release/e.exe --model codemaker/deepseek-flash --output demo.mp4 --preflight
node tools/record-demo.mjs --eagent target/release/e.exe --model codemaker/deepseek-flash --output demo.mp4
node tools/record-demo.mjs --profile full --eagent target/release/e.exe --model codemaker/deepseek-flash --output demo-full.mp4
```

Replace `--model` with an **exact** provider/model entry in the local Pi catalog. Configure that route as Pi's default before recording. The script checks the catalog and default before opening the TUI because the first send starts Pi and uses its configured route; full mode also checks supported reasoning efforts. Default mode requires neither reasoning support nor a second route. In full mode, `--compare-model provider/model` optionally chooses a different verified resting route; by default it prefers another available model. `--preflight` checks tools and routes without generating. The live run makes two model requests at most in the current scenario; it has a four-call safety cap, a three-minute deadline per request in full mode (default mode shares a 30-second recording budget), and no automatic retries. Model calls may incur cost. Do not run another `e` instance against the same frontend settings concurrently.

Full mode temporarily uses the existing frontend config to demonstrate model marks and default effort; default mode skips these changes. It backs up frontend config and restores its own changes on exit. If another writer changes the file, it leaves that change intact and reports the backup directory for manual review. The e store, its native sessions and config backups stay in the current user's temp directory; the synthetic workspace uses the Windows Public directory so the recorded footer does not show a personal home path. Only the script-owned temporary workspace and processes are cleaned up. Pi authentication remains in its native store.

A successful run writes `demo.mp4` and `demo.mp4.json` (profile, duration cap, duration, pacing, routes, and edit disclosure). It does not overwrite an existing video. Commands and prompts are typed one character at a time with no added delay between characters, so the visible pace is the per-character call latency (about 80 ms in practice). The completed input remains visible for one second before Enter; menu/navigation keys also have a one-second gap. Model output is not slowed. The current exporter preserves every recorded frame at normal speed. Default mode rejects exports longer than 30 seconds and publishes no video on timeout; model latency is unpredictable, so a successful run within the cap is not guaranteed. There are no automatic retries, hidden cuts, or speedups. Full mode's 90-second target is temporarily advisory during pacing review; longer videos are reported in the sidecar rather than rejected. Trimming slow generations without hiding interactions remains to be implemented. `tui-test` renders terminal output, not the exact pixels or decorations of Windows Terminal. Inspect every scene and the footer for private information before sharing a video. No subtitles or audio are added.
