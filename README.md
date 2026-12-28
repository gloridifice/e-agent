<div align="center">

<img src="readme/logo.png" alt="e logo" width="128">

# e

English | [简体中文](readme/README.zh-CN.md) | [日本語](readme/README.ja-JP.md) | [Français](readme/README.fr-FR.md)

</div>

**e is a performance-focused, auditable, and attention-friendly multi-agent frontend, available as both a desktop app and a TUI.**

Use [Pi](https://pi.dev/), [Codex](https://developers.openai.com/codex/cli/), [Claude Code](https://code.claude.com/docs/en/overview), [Cursor](https://cursor.com/cli), [Antigravity](https://antigravity.google/docs/getting-started/?tab=cli), and [DeepSeek Harness (DSH)](https://github.com/deepseek-ai/deepseek-harness) through their native CLIs. Start a conversation on desktop and pick it up in the terminal, or vice versa.

<div align="center">

[Website & interactive demo](https://blog.koiro.xyz/sites/e-desktop/) · [Download](https://github.com/gloridifice/e-agent/releases)

</div>

## Performance, Auditability, and Attention

| Desktop benchmark | Result |
|---|---:|
| Offscreen scroll time (P50) | **8.648 ms** |
| Idle memory with 10 tabs open (USS) | **80.203 MiB** |

<details>
<summary>Benchmark methodology</summary>

Windows release build · 2400 × 1600 px · 200% scaling

- CPU: Intel Core i9-13900HX
- GPU: NVIDIA GeForce RTX 5070 Ti Laptop GPU

In a 2,000-message mock conversation, we timed scrolling from event dispatch through GPU readback, excluding display time. The result is the median of the per-run P50s across seven runs.

For memory, we took the median of five idle readings per hidden mock run, then the median across seven runs. We measured only the desktop process’s USS, excluding `e-server`, agent processes, and GPU memory.

</details>

The desktop app uses GPUI instead of an embedded browser to stay responsive and keep memory use low. A restrained color palette, clear visual hierarchy, and collapsed groups of routine tool calls help you focus on the code. When you need to check what an agent did, you can expand those groups and review command output, saved diffs, and delegated tasks.

## Quick Start

### Desktop

![A desktop conversation with a formula, Rust code and a Mermaid flowchart. Tool Preview shows the file diff on the right.](readme/desktop.webp)

The desktop app includes the terminal interface (TUI) and local service. No separate installation is needed.

**Windows x64** · WinGet

```powershell
winget install --id Gloridifice.EAgent -e
```

**macOS 14+** · Apple Silicon

```bash
brew install --cask gloridifice/tap/e-agent
```

[GitHub Releases](https://github.com/gloridifice/e-agent/releases) also offers a Windows installer, a portable ZIP and a macOS DMG. Use the Windows downloads if WinGet can't find the package yet.

Open e, add a project folder and select an agent.

### Terminal only

If you only need the TUI, choose one of the following methods.

**Scoop** · Windows x64

```powershell
scoop bucket add gloridifice https://github.com/gloridifice/scoop-bucket
scoop install gloridifice/e-agent-tui
```

**Homebrew** · macOS 14+ (Apple Silicon) / Linux x64

```bash
brew install gloridifice/tap/e-agent-tui
```

**mise** · Windows / macOS / Linux

```bash
mise use -g 'github:gloridifice/e-agent[matching=TUIONLY_]'
```

To install manually, download the `TUIONLY_` archive for Windows x64, Linux x64, or macOS (Apple Silicon) from [GitHub Releases](https://github.com/gloridifice/e-agent/releases). Verify it against `SHA256SUMS`, then put `e` and `e-server` together in a directory on `PATH`.

In your project directory, run:

```bash
e
```

Use `e --help` for launch options or `/help` in the TUI for keyboard shortcuts.

### Connect an agent

Just install your agent’s official CLI and sign in.

🟢 Complete and validated through long-term use  
🟡 Supported but not yet validated through long-term use

| Agent | Support | 
|---|---|
| Pi | 🟢 | 
| Codex | 🟢 |
| Claude Code | 🟡 | 
| Cursor | 🟡 | 
| Antigravity | 🟡 | 
| DeepSeek Harness (DSH) | 🟡 | 

If you’d like us to support another agent, feel free to open an issue.
A local cutoff limits the context sent on the next turn without deleting history. See [Agent compatibility](doco/specs/agent-admission.md) for qualification criteria.

### Update

- **Windows desktop:** Use the in-app updater or the original installation method.
- **Package manager:** Upgrade with the manager you used to install e.
- **Manual installation:** Download the latest [GitHub Release](https://github.com/gloridifice/e-agent/releases/latest). Rerun the installer or replace the entire app or portable package. For the TUI, replace `e` and `e-server` together.

> Keep separate Desktop and TUI installations on the same release. Before updating outside the app, close both clients and stop `e-server`.

## Features

### Both frontends

- Resume saved conversations, queue prompts, and switch models or reasoning effort between turns.
- Hand a conversation off to another agent or delegate work in the background. Support varies by agent.
- Review streaming Markdown, highlighted code, tables, diagrams, and diffs.
- Use `/btw` to ask a side question on any attached agent.

### Desktop

- Organize conversations by project, arrange tabs and panes, and dock an integrated terminal.
- Browse image galleries, charts, and formulas. Reference local files by dropping them into the composer.
- Dictate prompts locally or in the cloud and check subscription usage for supported agents.

### TUI

https://github.com/user-attachments/assets/45a75c55-7e3b-4af3-b1e2-1c6306b80358

- Inspect output in a resizable Preview pane or Reading mode. Fork or clone conversations into side-by-side panes.
- Edit multiline prompts with input history, command completion, and path completion.
- Run local shell commands with your permissions, outside model context and agent history.

## Configuration

Open Settings on desktop or `/settings` in the TUI. Both share [common preferences](doco/specs/configuration-and-storage.md) and support English and Simplified Chinese. In the TUI, use `/econfig` to locate your configuration or customize [key bindings](doco/guides/key-mapping.md) and [themes](crates/e-tui/assets/themes/).

## Build from Source

Requires Git and Rust/Cargo. See the [development guide](doco/guides/development.md) for platform prerequisites and desktop packaging.

```bash
git clone --recurse-submodules https://github.com/gloridifice/e-agent.git
cd e-agent
```

Desktop, TUI, and service (Windows):

```bash
cargo build --release --locked -p e-agent -p e-desktop --bins
```

TUI and service only:

```bash
cargo build --release --locked -p e-agent --bins
```

Binaries are in `target/release/`.

## License

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

## Development

**We’re not accepting pull requests while we set up CI for external contributions.**

[Open an issue](https://github.com/gloridifice/e-agent/issues/new/choose) in English or Chinese. Search existing issues first and keep each report to one problem. For bugs, include steps to reproduce and what you expected. For feature requests, describe the problem you want to solve. Remove credentials and private data before posting.

[Documentation](doco/README.md) · [Architecture](doco/architecture.md) · [Testing](doco/guides/testing.md) · [Troubleshooting](doco/guides/troubleshooting.md)
