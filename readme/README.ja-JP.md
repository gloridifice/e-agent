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

## 主な特徴

### パフォーマンス

| デスクトップ版の実測値 | 結果 |
|---|---:|
| 履歴 2,000 件の会話でのスクロール処理時間 | **5.60 ms** |
| 待機時の専有メモリ（USS） | **38.43 MiB** |

<details>
<summary>測定方法</summary>

スクロール処理時間は、リリースビルドで 7 回測定した各回の P50 の中央値です。入力から画面表示までの遅延ではありません。

非表示のデモを 7 回起動し、毎回待機時に 5 回測定したデスクトッププロセスの USS の中央値です。`e-server`、エージェントプロセス、GPU メモリは含みません。

</details>

デスクトップ版は GPUI を採用し、ブラウザーエンジンを組み込んでいません。開発では、滑らかな操作感とメモリ使用量の抑制を重視しています。

### 監査性

ツール呼び出し、コマンド出力、保存された差分、委任したタスクを後から確認し、エージェントの作業を検証できます。

### 集中しやすい表示

定型的なツール呼び出しはまとめて折りたたみ、必要なときだけ詳細を表示できます。

## クイックスタート

### デスクトップ版

[GitHub Releases](https://github.com/gloridifice/e-agent/releases) からインストーラー（`setup.exe`）またはポータブル版 ZIP をダウンロードします。どちらもデスクトップアプリ、TUI、ローカルサービスを含みます。e を開き、プロジェクトフォルダーを追加してエージェントを選択します。

> 現在、デスクトップ版は Windows x64 のみ対応しています。他のプラットフォームにも対応する予定です。

### TUI（Windows・Linux x64）

[crates.io](https://crates.io/crates/e-agent) からターミナルクライアントとローカルサービスをインストールします。

```bash
cargo install e-agent --locked
```

または [GitHub Releases](https://github.com/gloridifice/e-agent/releases) から Windows 用 ZIP か Linux 用 tarball をダウンロードし、`SHA256SUMS` で検証してから、`e` と `e-server` を `PATH` の通った同じディレクトリに展開します。

プロジェクトディレクトリで `e` を実行します。起動オプションは `e --help`、キーボードショートカットは TUI 内の `/help` で確認できます。

### エージェントの接続

少なくとも 1 つのエージェントをインストールし、純正 CLI からログインします。認証情報とネイティブセッションは各エージェントが管理します。

- **Pi（既定）：** `npm install --global @earendil-works/pi-coding-agent`
- **Codex、Claude Code、Cursor、Antigravity：** 対応する CLI（`codex`、`claude`、Cursor Agent、`agy`）をインストールして `PATH` に追加します。
- **DSH：** [Git](https://git-scm.com/) をインストールし、`npm install --global pnpm @deepseek-ai/dsh`、`e dsh setup` の順に実行します。現在のブリッジでは接続ごとにプロンプトの送信を 1 回だけ試行できます。[DSH 連携ガイド](../doco/guides/dsh-integration.md)を参照してください。

### 更新

両クライアントを閉じて `e-server` を停止します。インストーラーの再実行、ポータブル版の入れ替え、同じリリースの CLI バイナリ 2 本の入れ替え、または Cargo インストールコマンドの再実行で更新できます。Cargo で `e-server` を別パッケージとしてインストールしている場合は先に削除してください。DSH を使う場合は、e または DSH の更新後に `e dsh setup` を再実行し、DSH を再起動します。

## 機能

### 共通機能

- 保存した会話の再開、プロンプトのキュー登録、ターン間でのモデルや推論レベルの変更。
- 別のエージェントへの会話の引き継ぎや、バックグラウンドでのタスク委任。対応範囲はエージェントによって異なります。
- Markdown のストリーミング表示、コードの構文強調、表、図、差分の表示。

### デスクトップ版

![数式、Rust コード、Mermaid フローチャートを含む会話と、右側のツールプレビューに表示されたファイルの差分](desktop.webp)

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
