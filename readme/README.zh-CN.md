<div align="center">

<img src="logo.png" alt="e 标志" width="128">

# e

[English](../README.md) | 简体中文 | [日本語](README.ja-JP.md) | [Français](README.fr-FR.md)

</div>

**e 是一款多智能体前端，专注于性能、执行过程的可追溯性，以及减少不必要的注意力消耗。支持桌面应用和终端界面（TUI）。**

通过原生 CLI 使用 [Pi](https://pi.dev/)、[Codex](https://developers.openai.com/codex/cli/)、[Claude Code](https://code.claude.com/docs/en/overview)、[Cursor](https://cursor.com/cli)、[Antigravity](https://antigravity.google/docs/getting-started/?tab=cli) 和 [DeepSeek Harness（DSH）](https://github.com/deepseek-ai/deepseek-harness)。桌面端和终端共享会话历史，可以在一端开始对话，在另一端继续。

<div align="center">

[官网与在线体验](https://blog.koiro.xyz/sites/e-desktop/) · [下载](https://github.com/gloridifice/e-agent/releases)

</div>

## 主要特点

### 性能

| 桌面端性能实测 | 结果 |
|---|---:|
| 2,000 条会话记录下的单次滚动处理耗时 | **5.60 ms** |
| 空闲时的私有驻留内存（USS） | **38.43 MiB** |

<details>
<summary>测试方法</summary>

滚动处理耗时取 7 轮 Release 测试各自 P50 的中位数，不代表端到端输入延迟。

独立启动 7 次隐藏的模拟窗口，每次空闲时采样 5 次，取桌面进程 USS 的中位数。不含 `e-server`、智能体进程和显存。

</details>

e 基于 GPUI，无嵌入浏览器引擎。并在开发过程中注重流畅度和内存占用。

### 可审计性

随时回看工具调用、命令输出、代码变更和委派任务，核查智能体的执行过程。

### 注意力

常规工具调用自动分组折叠，便于跟踪任务进展，需要时再展开查看细节。

## 快速开始

### 桌面端

从 [GitHub Releases](https://github.com/gloridifice/e-agent/releases) 下载安装程序（`setup.exe`）或便携版 ZIP。两者均包含桌面应用、TUI 和本地服务。打开 e，添加项目目录，选择智能体。

> 目前仅支持 Windows x64，其余版本在计划中

### 终端界面（Windows 和 Linux x64）

通过 [crates.io](https://crates.io/crates/e-agent) 安装终端客户端和本地服务：

```bash
cargo install e-agent --locked
```

也可以从 [GitHub Releases](https://github.com/gloridifice/e-agent/releases) 下载 Windows ZIP 或 Linux 压缩包，对照 `SHA256SUMS` 校验后，将 `e` 和 `e-server` 解压到 `PATH` 中的同一目录。

在项目目录中运行 `e`。使用 `e --help` 查看启动选项，或在 TUI 中输入 `/help` 查看快捷键。

### 连接智能体

至少安装一个智能体，并通过其原生 CLI 登录。各智能体独立管理凭据和原生会话。

- **Pi（默认）：** `npm install --global @earendil-works/pi-coding-agent`
- **Codex、Claude Code、Cursor 或 Antigravity：** 安装对应的 CLI（`codex`、`claude`、Cursor Agent 或 `agy`），并将其加入 `PATH`。
- **DSH：** 安装 [Git](https://git-scm.com/)，依次运行 `npm install --global pnpm @deepseek-ai/dsh` 和 `e dsh setup`。当前桥接组件在每次连接中仅允许尝试发送一次提示，详见 [DSH 集成指南](../doco/guides/dsh-integration.md)。

### 更新

关闭两个客户端并停止 `e-server`。根据安装方式，重新运行安装程序、替换整个便携包、同时替换同一版本的两个命令行程序，或重新运行 Cargo 安装命令。如果 Cargo 将 `e-server` 列为独立安装的包，请先卸载该包。使用 DSH 的用户在更新 e 或 DSH 后还需重新运行 `e dsh setup` 并重启 DSH。

## 功能

### 通用功能

- 恢复已保存的会话、排队发送提示，在对话轮次之间切换模型或调整推理强度。
- 将会话交接给其他智能体，或在后台委派任务。具体支持情况因智能体而异。
- 查看流式渲染的 Markdown、语法高亮代码、表格、图表和代码差异。

### 桌面端

![桌面端会话展示公式、Rust 代码和 Mermaid 流程图，右侧工具预览显示文件改动](desktop.webp)

- 按项目管理会话，通过标签页和分栏组织工作区，自由停靠集成终端。
- 查看图片集、图表和公式，拖放本地文件到输入框即可引用。
- 使用本地或云端语音识别输入提示，查看受支持智能体的订阅用量。

### 终端界面（TUI）

https://github.com/user-attachments/assets/45a75c55-7e3b-4af3-b1e2-1c6306b80358

- 通过可调整大小的预览面板或阅读模式查看输出，将会话分叉或克隆到并排窗格。
- 多行编辑提示，支持输入历史、命令补全和路径补全。
- 以当前用户权限执行本地 Shell 命令，命令和输出不写入模型上下文或智能体历史。

## 配置

在桌面端打开设置，或在 TUI 中输入 `/settings`。两端共享[通用偏好设置](../doco/specs/configuration-and-storage.md)，界面支持英语和简体中文。在 TUI 中使用 `/econfig` 定位配置目录，也可以自定义[快捷键](../doco/guides/key-mapping.md)和[主题](../crates/e-tui/assets/themes/)。

## 从源码构建

需要 Git 和 Rust/Cargo。各平台的环境要求和桌面端打包方法请参阅[开发指南](../doco/guides/development.md)。

```bash
git clone --recurse-submodules https://github.com/gloridifice/e-agent.git
cd e-agent
```

构建桌面端、TUI 和本地服务（Windows）：

```bash
cargo build --release --locked -p e-agent -p e-desktop --bins
```

仅构建 TUI 和本地服务：

```bash
cargo build --release --locked -p e-agent --bins
```

构建产物位于 `target/release/`。

## 许可证

采用 [MIT](../LICENSE-MIT) 或 [Apache-2.0](../LICENSE-APACHE) 许可证，可任选其一。

## 开发

**由于外部贡献的 CI 验证流程尚未就绪，目前暂不接受 Pull Request。**

欢迎用中文或英文[提交 Issue](https://github.com/gloridifice/e-agent/issues/new/choose)。提交前请先搜索已有 Issue，每条只讨论一个问题。报告缺陷时请说明复现步骤和预期结果；提出功能建议时请描述希望解决的实际问题。发布前请移除凭据和隐私信息。

[文档索引](../doco/README.md) · [项目架构](../doco/architecture.md) · [测试](../doco/guides/testing.md) · [故障排查](../doco/guides/troubleshooting.md)
