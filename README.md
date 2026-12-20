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

## Highlights

### Performance

| Desktop benchmark | Result |
|---|---:|
| Scroll processing time in a 2,000-item conversation | **5.60 ms** |
| Idle private memory (USS) | **38.43 MiB** |

<details>
<summary>Benchmark methodology</summary>

Scroll time is the median of the per-run P50s across seven runs of a release build. It does not measure end-to-end input latency.

Memory is the median USS of the desktop process across seven hidden mock runs, with five idle readings per run. It excludes `e-server`, agent processes, and GPU memory.

</details>

The desktop app uses GPUI without an embedded browser engine. We focus on keeping the interface responsive and memory use low.

### Auditability

Revisit tool calls, command output, saved diffs, and delegated tasks to check what an agent did.

### Attention

Routine tool calls fold into compact groups. Expand them when you need the details.

## Quick Start

### Desktop

Download the installer (`setup.exe`) or portable ZIP from [GitHub Releases](https://github.com/gloridifice/e-agent/releases). Both include the desktop app, TUI, and local service. Open e, add a project folder, and select an agent.

> The desktop app currently supports Windows x64 only. Support for other platforms is planned.

### TUI (Windows and Linux x64)

Install the terminal client and local service from [crates.io](https://crates.io/crates/e-agent):

```bash
cargo install e-agent --locked
```

Alternatively, download the Windows ZIP or Linux tarball from [GitHub Releases](https://github.com/gloridifice/e-agent/releases), verify it against `SHA256SUMS`, and put `e` and `e-server` together in a directory on `PATH`.

Run `e` in your project directory. Use `e --help` for launch options or `/help` in the TUI for keyboard shortcuts.

### Connect an agent

Install at least one agent and sign in through its native CLI. Each agent manages its own credentials and native sessions.

- **Pi (default):** `npm install --global @earendil-works/pi-coding-agent`
- **Codex, Claude Code, Cursor, or Antigravity:** Install the corresponding CLI (`codex`, `claude`, Cursor Agent, or `agy`) and put it on `PATH`.
- **DSH:** Install [Git](https://git-scm.com/), run `npm install --global pnpm @deepseek-ai/dsh`, then `e dsh setup`. The bridge currently supports one prompt attempt per connection. See the [DSH guide](doco/guides/dsh-integration.md).

### Update

Close both clients and stop `e-server`. Rerun the installer, replace the portable package or both CLI binaries from the same release, or repeat the Cargo install command. If Cargo lists `e-server` as a separate package, uninstall that package first. DSH users should rerun `e dsh setup` and restart DSH after updating e or DSH.

## Features

### Both frontends

- Resume saved conversations, queue prompts, and switch models or reasoning effort between turns.
- Hand a conversation off to another agent or delegate work in the background. Support varies by agent.
- Review streaming Markdown, highlighted code, tables, diagrams, and diffs.

### Desktop

![A desktop conversation with a formula, Rust code and a Mermaid flowchart. Tool Preview shows the file diff on the right.](readme/desktop.webp)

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
