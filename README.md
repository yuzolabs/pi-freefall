# my-repository-template

AI コーディングエージェント（Pi）での開発を前提にしたリポジトリテンプレートです。セキュリティスキャン、Dependabot による依存更新、Markdown の lint を備えています。

## 前提条件

開発には以下のツールが必要です。

- Git
- Bun
- uv
- Pi

Pi はホスト上で直接動作します。隔離用のコンテナは提供していません。外部への通信やファイル操作の制限は、Pi 側の権限設定で行います。

## テンプレートの使い始め方

1. GitHub のリポジトリ画面で「Use this template」から「Create a new repository」を選択し、新しいリポジトリ（例: `my-app`）を作成します。
2. 作成したリポジトリをクローンします。

   ```bash
   git clone https://github.com/your-org/my-app.git
   cd my-app
   ```

3. クローンしたディレクトリで初期設定コマンドを実行し、`my-repository-template` をリポジトリ名に置換して依存関係をインストールします。

   ```bash
   REPO_NAME=$(basename "$(git rev-parse --show-toplevel)")
   sed -i "s/my-repository-template/$REPO_NAME/g" package.json pyproject.toml bun.lock uv.lock
   bun install --frozen-lockfile
   uv sync --locked
   uv run prek install
   ```

   macOS 標準の BSD sed を使う場合は、`sed -i ''` と指定してください。`prek` は uv の dev グループに含まれるため、`uv run prek install` で実行します。

## 検証

変更後は次のコマンドで品質と動作を確認できます。

- `bun run check` は `lint:md`、`lint:docs`、`test` を順に実行します。
  - `lint:md` は markdownlint-cli2 で Markdown 全体を検査します。
  - `lint:docs` は textlint で `README.md`、`AGENTS.md`、`docs` 配下の日本語文書を検査します。
  - `test` は `.github/tests` の Python テストを実行します。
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
