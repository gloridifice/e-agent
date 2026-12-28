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

## 性能、可审计性与专注体验

| 桌面端性能实测 | 结果 |
|---|---:|
| 离屏滚动耗时（P50） | **8.648 ms** |
| 打开 10 个会话时的空闲内存（USS） | **80.203 MiB** |

<details>
<summary>测试方法</summary>

Windows Release 版 · 2400 × 1600 px · 200% 缩放

- CPU：Intel Core i9-13900HX
- GPU：NVIDIA GeForce RTX 5070 Ti Laptop GPU

在含 2,000 条消息的模拟对话中，从派发滚动事件计时到 GPU 画面回读完成，不含屏幕显示时间。取 7 轮测试各自 P50 的中位数。

独立启动 7 次隐藏的模拟窗口，每次空闲时采样 5 次，先取各轮中位数，再取 7 轮中位数。仅计桌面进程的私有驻留内存，不含 `e-server`、智能体进程和显存。

</details>

桌面端采用 GPUI，不嵌入浏览器引擎，兼顾操作流畅度和低内存占用。界面配色柔和、层次清晰，常规工具调用自动分组折叠，让你专注于代码。需要核查智能体的工作时，可以随时展开调用记录，回看命令输出、代码变更和委派任务。

## 快速开始

### 桌面端

![桌面端会话展示公式、Rust 代码和 Mermaid 流程图，右侧工具预览显示文件改动](desktop.webp)

桌面端自带终端界面（TUI）和本地服务，无需另行安装。

**Windows x64** · WinGet

```powershell
winget install --id Gloridifice.EAgent -e
```

**macOS 14 及以上** · Apple Silicon

```bash
brew install --cask gloridifice/tap/e-agent
```

也可以从 [GitHub Releases](https://github.com/gloridifice/e-agent/releases) 下载 Windows 安装程序、便携版 ZIP 或 macOS DMG。如果 WinGet 暂时搜不到包，请直接下载 Windows 版本。

打开 e，添加项目目录，选择智能体即可开始。

### 终端版

如果只需要终端界面，请选择以下任意一种方式安装。

**Scoop** · Windows x64

```powershell
scoop bucket add gloridifice https://github.com/gloridifice/scoop-bucket
scoop install gloridifice/e-agent-tui
```

**Homebrew** · macOS 14 及以上（Apple Silicon）/ Linux x64

```bash
brew install gloridifice/tap/e-agent-tui
```

**mise** · Windows / macOS / Linux

```bash
mise use -g 'github:gloridifice/e-agent[matching=TUIONLY_]'
```

如需手动安装，请从 [GitHub Releases](https://github.com/gloridifice/e-agent/releases) 下载适用于 Windows x64、Linux x64 或 macOS（Apple Silicon）的 `TUIONLY_` 压缩包。对照 `SHA256SUMS` 校验后，将 `e` 和 `e-server` 解压到 `PATH` 中的同一目录。

在项目目录中运行：

```bash
e
```

使用 `e --help` 查看启动选项，或在 TUI 中输入 `/help` 查看快捷键。

### 连接智能体

安装所选智能体的官方 CLI 并登录即可。

🟢 已完整支持，并经过长期使用验证<br>
🟡 已支持，但尚未经过长期使用验证

| 智能体 | 支持状态 |
|---|---|
| Pi | 🟢 |
| Codex | 🟢 |
| Claude Code | 🟡 |
| Cursor | 🟡 |
| Antigravity | 🟡 |
| DeepSeek Harness (DSH) | 🟡 |

如果希望支持其他智能体，欢迎提交 Issue。
本地截断限制下一轮发送的上下文，不删除聊天记录。验证标准见[智能体兼容性](../doco/specs/agent-admission.md)。

### 更新

- **Windows 桌面端**：支持应用内更新，也可以通过原安装渠道更新。
- **包管理器安装**：使用原包管理器的升级命令。
- **手动安装**：从 [GitHub Releases](https://github.com/gloridifice/e-agent/releases/latest) 下载最新版，重新运行安装程序，或整体替换应用或便携包。终端版请同时替换 `e` 和 `e-server`。

> 如果分别安装了桌面端和终端版，请保持版本一致。通过包管理器或手动升级前，请关闭两个客户端并停止 `e-server`。

## 功能

### 通用功能

- 恢复已保存的会话、排队发送提示，在对话轮次之间切换模型或调整推理强度。
- 将会话交接给其他智能体，或在后台委派任务。具体支持情况因智能体而异。
- 查看流式渲染的 Markdown、语法高亮代码、表格、图表和代码差异。
- 连接任一智能体后，都可用 `/btw` 临时提问。

### 桌面端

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
