<div align="center">

<img src="logo.png" alt="e のロゴ" width="128">

# e

[English](../README.md) | [简体中文](README.zh-CN.md) | 日本語 | [Français](README.fr-FR.md)

</div>

**e は、処理性能と実行履歴の検証しやすさを重視し、作業中の集中を妨げないよう設計したマルチエージェント用フロントエンドです。デスクトップアプリとターミナル UI（TUI）を提供しています。**

[Pi](https://pi.dev/)、[Codex](https://developers.openai.com/codex/cli/)、[Claude Code](https://code.claude.com/docs/en/overview)、[Cursor](https://cursor.com/cli)、[Antigravity](https://antigravity.google/docs/getting-started/?tab=cli)、[DeepSeek Harness（DSH）](https://github.com/deepseek-ai/deepseek-harness) をそれぞれの純正 CLI 経由で利用できます。デスクトップで始めた会話をターミナルで続けることも、その逆も可能です。

<div align="center">

[公式サイト・体験デモ](https://blog.koiro.xyz/sites/e-desktop/) · [ダウンロード](https://github.com/gloridifice/e-agent/releases)

</div>

## パフォーマンス、監査性、集中しやすい設計

| デスクトップ版の実測値 | 結果 |
|---|---:|
| オフスクリーンでのスクロール時間（P50） | **8.648 ms** |
| 10 タブを開いた状態の待機時メモリ（USS） | **80.203 MiB** |

<details>
<summary>測定方法</summary>

Windows リリースビルド · 2400 × 1600 px · 表示倍率 200%

- CPU：Intel Core i9-13900HX
- GPU：NVIDIA GeForce RTX 5070 Ti Laptop GPU

2,000 件のメッセージを含む模擬会話で、スクロールイベントの送出から GPU の描画結果の読み戻しまでを計測しました。画面表示にかかる時間は含みません。結果は 7 回の測定で得た P50 の中央値です。

非表示のデモを 7 回起動し、待機時に各 5 回測定しました。各回の中央値から全体の中央値を求めました。デスクトッププロセスの USS のみが対象で、`e-server`、エージェントプロセス、GPU メモリは含みません。

</details>

デスクトップ版はブラウザーエンジンを組み込まずに GPUI を採用し、メモリ使用量を抑えながら軽快に動作します。落ち着いた配色とメリハリのある画面構成に加え、定型的なツール呼び出しをまとめて折りたたむことで、コードに集中できます。エージェントの作業を確認したいときは、呼び出し履歴を展開し、コマンド出力や保存された差分、委任したタスクを振り返れます。

## クイックスタート

### デスクトップ版

![数式、Rust コード、Mermaid フローチャートを含む会話と、右側のツールプレビューに表示されたファイルの差分](desktop.webp)

デスクトップ版にはターミナル UI（TUI）とローカルサービスが付属しているため、別途インストールする必要はありません。

**Windows x64** · WinGet

```powershell
winget install --id Gloridifice.EAgent -e
```

**macOS 14 以降** · Apple Silicon

```bash
brew install --cask gloridifice/tap/e-agent
```

[GitHub Releases](https://github.com/gloridifice/e-agent/releases) から Windows 用インストーラー、ポータブル版 ZIP、macOS 用 DMG もダウンロードできます。WinGet でまだパッケージが見つからない場合は、Windows 版を直接ダウンロードしてください。

e を開き、プロジェクトフォルダーを追加してエージェントを選択します。

### ターミナル版

TUI のみを使う場合は、次のいずれかの方法でインストールします。

**Scoop** · Windows x64

```powershell
scoop bucket add gloridifice https://github.com/gloridifice/scoop-bucket
scoop install gloridifice/e-agent-tui
```

**Homebrew** · macOS 14 以降（Apple Silicon）/ Linux x64

```bash
brew install gloridifice/tap/e-agent-tui
```

**mise** · Windows / macOS / Linux

```bash
mise use -g 'github:gloridifice/e-agent[matching=TUIONLY_]'
```

手動でインストールするには、[GitHub Releases](https://github.com/gloridifice/e-agent/releases) から Windows x64、Linux x64、macOS（Apple Silicon）用の `TUIONLY_` アーカイブをダウンロードします。`SHA256SUMS` で検証してから、`e` と `e-server` を `PATH` の通った同じディレクトリに展開します。

プロジェクトディレクトリで次のコマンドを実行します。

```bash
e
```

起動オプションは `e --help`、キーボードショートカットは TUI 内の `/help` で確認できます。

### エージェントの接続

使いたいエージェントの公式 CLI をインストールしてログインするだけです。

🟢 対応が完了し、長期利用で検証済み<br>
🟡 対応済みだが、長期利用での検証はまだ

| エージェント | 対応状況 |
|---|---|
| Pi | 🟢 |
| Codex | 🟢 |
| Claude Code | 🟡 |
| Cursor | 🟡 |
| Antigravity | 🟡 |
| DeepSeek Harness (DSH) | 🟡 |

ほかのエージェントへの対応をご希望の場合は、お気軽に Issue を作成してください。
ローカルでの切り詰めは次のターンに送るコンテキストを制限します。会話履歴は削除しません。検証基準は[エージェントの互換性](../doco/specs/agent-admission.md)を参照してください。

### 更新

- **Windows デスクトップ版**：アプリ内の更新機能か、インストール時と同じ方法で更新します。
- **パッケージマネージャー**：インストールに使ったパッケージマネージャーで更新します。
- **手動インストール**：[GitHub Releases](https://github.com/gloridifice/e-agent/releases/latest) から最新版をダウンロードし、インストーラーを再実行するか、アプリまたはポータブル版を丸ごと入れ替えます。ターミナル版は `e` と `e-server` を一緒に入れ替えます。

> デスクトップ版とターミナル版を別々にインストールした場合は、バージョンを揃えてください。アプリ外から更新する前に、両クライアントを閉じて `e-server` を停止してください。

## 機能

### 共通機能

- 保存した会話の再開、プロンプトのキュー登録、ターン間でのモデルや推論レベルの変更。
- 別のエージェントへの会話の引き継ぎや、バックグラウンドでのタスク委任。対応範囲はエージェントによって異なります。
- Markdown のストリーミング表示、コードの構文強調、表、図、差分の表示。
- 接続中のどのエージェントにも、`/btw` で本題とは別の質問ができます。

### デスクトップ版

- プロジェクトごとに会話を管理し、タブや分割ペイン、ドッキング可能な内蔵ターミナルを配置できます。
- 画像ギャラリー、グラフ、数式を表示できます。入力欄にファイルをドロップするとローカルファイルを参照できます。
- ローカルまたはクラウドでの音声入力に対応し、一部のエージェントではサブスクリプションの利用状況も確認できます。

### TUI

https://github.com/user-attachments/assets/45a75c55-7e3b-4af3-b1e2-1c6306b80358

- サイズ変更可能なプレビューや閲覧モードで出力を確認し、会話を分岐・複製して並べて表示できます。
- 複数行の入力、入力履歴、コマンドやパスの補完に対応しています。
- ユーザー自身の権限でローカルシェルコマンドを実行できます。モデルのコンテキストやエージェントの履歴には残りません。

## 設定

デスクトップ版では設定画面を開き、TUI では `/settings` を入力します。両者は[基本設定](../doco/specs/configuration-and-storage.md)を共有し、英語と簡体字中国語に対応しています。TUI では `/econfig` で設定場所を確認し、[キー割り当て](../doco/guides/key-mapping.md)や[テーマ](../crates/e-tui/assets/themes/)を変更できます。

## ソースからビルド

Git と Rust/Cargo が必要です。各環境の要件やデスクトップ版のパッケージ作成方法は[開発ガイド](../doco/guides/development.md)を参照してください。

```bash
git clone --recurse-submodules https://github.com/gloridifice/e-agent.git
cd e-agent
```

デスクトップ版、TUI、ローカルサービス（Windows）：

```bash
cargo build --release --locked -p e-agent -p e-desktop --bins
```

TUI とローカルサービスのみ：

```bash
cargo build --release --locked -p e-agent --bins
```

バイナリは `target/release/` に出力されます。

## ライセンス

[MIT](../LICENSE-MIT) または [Apache-2.0](../LICENSE-APACHE) のいずれかを選択できます。

## 開発

**外部からのコード変更を検証する CI 環境が整うまで、プルリクエストは受け付けていません。**

[Issue の投稿](https://github.com/gloridifice/e-agent/issues/new/choose)には英語または中国語をご利用ください。投稿前に既存の Issue を検索し、1 件につき 1 つの問題を扱ってください。不具合には再現手順と期待した結果を、機能の提案には解決したい課題を記載してください。公開前に認証情報や個人情報を削除してください。

[ドキュメント](../doco/README.md) · [アーキテクチャ](../doco/architecture.md) · [テスト](../doco/guides/testing.md) · [トラブルシューティング](../doco/guides/troubleshooting.md)
