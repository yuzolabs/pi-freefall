# pi-freefall

Windows x64 日本語環境向けの Pi デスクトップ操作・音声対話クライアントです。

## 前提条件

実行と開発には以下の環境が必要です。

- Windows x64（日本語版）
- Rust（stable MSVC ツールチェーン）および Windows SDK
- Node.js と認証済みの npm 版 Pi（1.10.0）
- `pi-agent-computer-use` 拡張機能（検証済み: 0.2.6）

```powershell
pi install npm:pi-agent-computer-use
```

Pi はホスト上で直接動作します。隔離用のコンテナは提供していません。外部への通信やファイル操作の制限は、Pi 側の権限設定で行います。

## 起動方法

リポジトリのルートで次のコマンドを実行して起動します。

```powershell
cargo run --locked
```

`src/pi.rs` に従い、起動時に以下の拡張機能を探索します。

- `pi-agent-computer-use`: `COMPUTER_USE_EXTENSION` の指定、または `PI_CODING_AGENT_DIR`（未設定時は `~/.pi/agent`）配下の `npm/node_modules/pi-agent-computer-use/src/index.ts`
- `bridge/freefall-guard.ts`: `FREEFALL_GUARD_EXTENSION` の指定、実行ファイルの親ディレクトリ（最大 4 階層上まで）、カレントディレクトリ、またはビルド時のマニフェストディレクトリ配下（配布・移動時は `bridge/freefall-guard.ts` の同梱が必要です）

## モードと基本操作

トレイアイコンの右クリックやウィンドウから次の 3 つのモードを切り替えられます。

- Guide: 画面を読み取り、次にユーザーが取るべき操作手順を案内します（操作は実行しません）。
- Dry-run: 画面を読み取り、実行予定の操作案を説明します（操作は実行しません）。
- Drive: ウィンドウを操作します。変更操作（`computer_window`、`computer_click`、`computer_type`）のたびに確認を求めます。実行できるのは単発クリックと単行入力のみで、操作対象がメモ帳とは限りません。

緊急停止したい場合は `Ctrl+Alt+Esc` を押してください。システムトレイの右クリックからウィンドウの表示・終了やモード切替も行えます。

## コマンドと補助機能

入力欄から次のコマンドや補助機能を利用できます。操作の承認フロー（Drive モードでの確認）はそのまま維持されます。なお、Drive モードは同一 Windows セッションにつき 1 つのみ実行できます。

### アプリ別メモ（`/notes`）

アプリ名ごとにメモを保存し、明示的に実行したときだけ依頼とあわせて新しい Pi セッションへ送信します（最大 10 アプリ・各 5 件・1 件あたり 200 文字まで）。

- `/notes add <アプリ名> | <メモ>`: メモを追加します（例: `/notes add Mail | 署名は山田`）。
- `/notes show <アプリ名>`: 保存済みのメモを表示します。
- `/notes run <アプリ名> | <依頼>`: 指定名に一致するメモと依頼を新しい Pi セッションに送信し、終了時は以前の会話を復元せず新たな空のセッションを開始します（実際のウィンドウの存在や一致は保証しません）。
- `/notes remove <アプリ名>` / `/notes clear`: 指定したアプリのメモをすべて削除、または全アプリのメモを消去します。
- `/notes off` / `/notes on`: アプリ別メモ機能の無効化・有効化を切り替えます。

### ルーチン（`/routine`）

よく使う手順を名前付きで保存し、コマンドや音声から呼び出せます（最大 32 件）。実行時は座標再生ではなく、現在の画面状況に応じて再計画します。

- `/routine save <名前> <手順>`: ルーチンを保存します（例: `/routine save 朝 予定を確認する | 予定を要約する`）。
- `/routine list`: 保存済みのルーチン一覧を表示します。
- `/routine run <名前>`: 指定したルーチンを実行します。音声入力で `ルーチン朝を実行` のように話しかけても実行できます。
- `/routine remove <名前>`: ルーチンを削除します。

> アプリ別メモとルーチンは、どちらも `%LOCALAPPDATA%\PiFreefall` 配下に平文で保存されます。パスワードや API キーなどの秘密情報は入力・保存しないでください。

### ブラウザショートカット案内

Guide モードおよび Dry-run モードでは、対応するブラウザコマンドと一致する入力（例: `次のタブ` で `Ctrl+Tab`）に対して、ローカルでショートカットキーを案内します（キーの自動入力は行いません）。

## 音声機能（任意）

音声入力（ASR）と音声合成（TTS）を利用する場合は、公式の [speech.cpp](https://github.com/nyosegawa/speech.cpp/releases/tag/v0.18.1)（v0.18.1、Windows x64 ZIP）を検証して配置し、環境変数 `SPEECH_EXECUTABLE` に実行ファイルのパスを指定します。

- 音声設定画面で ASR と TTS を独立して選択できます（既定モデル: `qwen3-asr-0.6b` / `qwen3-tts-0.6b`、初期状態は無効）。
- 設定画面からモデルをダウンロード・検証して保存できます。
- `Ctrl+Space` を押しながら話し、キーを離すと認識結果が自動送信されます。
- 音声認識・音声合成自体はローカルで処理されますが、画面の読み取り結果や発話テキストは Pi モデルに送信される場合があります。

## 検証

変更後は次のコマンドで品質と動作を確認できます。

- `bun install --frozen-lockfile` で依存関係をインストールしたうえで、`bun run check` を実行すると `lint:md`、`lint:docs`、`test`、`check:rust`、`check:bridge` が順に実行されます。
  - `lint:md` は markdownlint-cli2 で Markdown 全体を検査します。
  - `lint:docs` は textlint で `README.md`、`AGENTS.md`、`docs` 配下の日本語文書を検査します。
  - `test` は `.github/tests` の Python テストを実行します。
- `cargo build --locked` でバイナリをビルドしたあと、`python tests/windows_smoke.py`（または `uv run python tests/windows_smoke.py`）で Windows スモークテストを実行できます。
- `uv run prek run --all-files` は Git フック（gitleaks、Semgrep、zizmor など）を全ファイルに対して実行します。

AI エージェント向けの作業手順と完了の条件は [AGENTS.md](AGENTS.md) にあります。

## git worktree での並列作業

worktrunk（`wt`）を使う場合は、次のコマンドで worktree を作成できます。

```bash
wt switch --create <branch>
```

配置場所を変更したい場合は、`~/.config/worktrunk/config.toml` の `worktree-path` を設定します。

```toml
worktree-path = "{{ repo_path }}/../{{ repo }}.worktrees/{{ branch | sanitize }}"
```

## Agent Skills

`.agents/skills/` 配下に次の 4 つのスキルを配置しています。

- `agent-browser`: `agent-browser` CLI を用いたブラウザ操作スキルです。
- `skill-creator`: 新しいスキルの作成と検証を支援するスキルです。
- `markdown-format`: Markdown の構文チェックと日本語を校正するリポジトリ独自のスキルです。
- `pr-description`: ブランチの差分から `pr.md` を生成するリポジトリ独自のスキルです。

`agent-browser` は [vercel-labs/agent-browser](https://github.com/vercel-labs/agent-browser) のコミット `4720bc3dd73f2c8f7c84f415adfa560330b924c4`（2026-11-13、Apache-2.0）から `skills/agent-browser/SKILL.md` と `LICENSE` を変更せずに取り込んだものです。
`skill-creator` は [anthropics/skills](https://github.com/anthropics/skills) のコミット `1ed29a03dc852d30fa6ef2ca53a67dc2c2c2c563`（2026-02-06、Apache-2.0、`LICENSE.txt` 同梱）から `skills/skill-creator/` を変更せずに取り込んだものです。
上流の最新版は評価用スクリプトが Claude Code（`.claude/commands` と `claude -p`）を前提にしているため、Pi を前提とするこのテンプレートではこの版に固定しています。
上流から取り込んだ 2 つのスキルは本文を編集しません。同期するときは上流の対象コミットからファイルを取得して上書きし、この README の取り込み元コミットを更新します。

## ブラウザ操作（agent-browser）

`.agents/skills/agent-browser` を利用する場合は、ホストに `agent-browser`（0.26.0 以降）とブラウザ本体を導入します。

```bash
npm install -g agent-browser
agent-browser install
```

macOS では `brew install agent-browser` でも導入できます。Linux でシステム依存パッケージも一緒に入れる場合は、`agent-browser install --with-deps` を実行します。既存の Chrome や Chromium を使う場合は、環境変数 `AGENT_BROWSER_EXECUTABLE_PATH` または `--executable-path` で実行ファイルを指定できます。

## セキュリティスキャン

危険なコードやシークレット漏洩が紛れ込むリスクを機械的に検出するため、[Semgrep](https://semgrep.dev/)（SAST）、[gitleaks](https://github.com/gitleaks/gitleaks)（シークレットスキャン）、[zizmor](https://github.com/zizmorcore/zizmor)（GitHub Actions 静的解析）を導入しています。

- Semgrep（コードの静的解析 / SAST）: `subprocess.call(cmd, shell=True)` や SQL インジェクションになりうる文字列結合などの危険な実装パターンを検出します。
- gitleaks（シークレットスキャン）: AWS キー、Slack トークン、Stripe の secret key などのハードコードを検出します。
- zizmor（GitHub Actions の静的解析）: `pull_request_target` による Pwn Request、キャッシュ汚染、`permissions` の過剰付与、テンプレートインジェクションといったワークフロー固有のサプライチェーンリスクを検出します。

> [!NOTE]
> Semgrep は `--config auto` でリポジトリの言語構成に合わせてコミュニティルールを自動選択します。gitleaks の誤検知が出た場合は `.gitleaks.toml` の `allowlist` に追記して運用してください。
> zizmor は `--persona pedantic` で厳しめの慣習やスタイル指摘まで出力します。設定は運用に合わせて変更してください。

セキュリティスキャナの版は `.pre-commit-config.yaml` を正とし、`.github/tests/test_security_scanner_versions.py` が CI との一致を検査します。
通常のコミット前フックの gitleaks はステージ済みの変更だけを検査します。
ローカルに取得済みの全履歴を検査するには `uv run prek run --all-files --hook-stage manual` を実行します。
履歴の誤検知は `.gitleaksignore` に fingerprint で登録します。

## 依存関係の自動更新

`.github/dependabot.yml` により、bun、uv、github-actions、pre-commit の 4 つを対象に依存関係を毎週確認します。ワークフローの Action はリリースタグで参照し、`.github/workflows/actions.lock` でコミットを固定しています。`uses:` を変更したときは `gh actions-lock` を実行してください。運用方針や自動マージの設定手順、ロックファイルの詳細は [Dependabot の自動更新](docs/dependabot.md) を参照してください。
