# Dependabot の自動更新

## 更新方針

`.github/dependabot.yml` で、次の依存関係を毎週確認します。
通常のバージョン更新には、公開直後の取り込みを避けるため、7 日間の cooldown を設定しています。
この待機期間はセキュリティ更新には適用されません。

- Bun: `package.json` と `bun.lock`
- uv: `pyproject.toml` と `uv.lock`
- GitHub Actions: `.github/workflows/` のアクション参照
- pre-commit: `.pre-commit-config.yaml` のフック参照

patch・minor 更新は、必須 CI の成功後に squash merge します。
major 更新も PR を作成しますが、自動マージは有効化せず、所有者が手動で確認します。
更新種別が不明な場合も手動確認が必要です。PR のタイトルやラベルは判定に使いません。

## 自動マージの権限

個人所有の public リポジトリで、所有者だけが Write 以上の権限を持つことを前提としています。
GitHub の標準権限では、Write 権限から自動マージの有効化だけを禁止できません。
所有者以外の共同作業者、GitHub App、デプロイキーに書き込み権限を付与しないでください。
所有者の PAT なども、ほかの利用者やワークフローに渡さないでください。

書き込み権限を持つワークフローは、`.github/workflows/dependabot-auto-merge.yml` だけです。
それ以外の CI は読み取り専用です。Actions の既定トークン権限も読み取り専用を維持します。
第三者の fork にあるワークフローへ書き込みトークンやシークレットを渡してはいけません。

`github-actions[bot]` という名前だけでは、実行元ワークフローを識別できません。
ワークフローの追加・変更時には `permissions` とトリガーを所有者が確認してください。
リポジトリを Organization に移す場合や Write 権限を追加する場合は、権限設計の見直しが必要です。
Organization 所有のリポジトリでは、今回の自動マージ用ジョブは実行しません。

## 安全性の確認

自動マージ用ワークフローは `pull_request_target` で起動し、GitHub API だけを操作します。
PR のコードの checkout、依存関係のインストール、キャッシュの復元は行いません。
使用するアクションはリリースタグで参照し、`.github/workflows/actions.lock` でコミットを固定しています。

有効化の前に、次の条件を確認します。

- PR 作成者が `dependabot[bot]` で、head と base がこのリポジトリにある。
- 全コミットの作成者が Dependabot で、GitHub による署名検証が成功している。
- 検証した末尾のコミットとイベントの head SHA が一致している。
- Dependabot のメタデータが patch または minor を示している。
- GitHub Actions 発行の `dependency-update-ci` を必須とする Ruleset が有効になっている。
- Ruleset で、マージ前に main の最新状態を取り込むことが必須になっている。

API の失敗や設定不足があれば、有効化せずに失敗します。
`--match-head-commit` によって古いイベントからのマージ操作を防ぎ、`--admin` は使いません。
所有者が手動で有効化した自動マージを、このワークフローが取り消すことはありません。

## 必須 CI

`dependency-update-ci` は、以下のすべてが成功した場合だけ成功します。
失敗・キャンセル・スキップされたジョブがあれば、マージを許可しません。

- `gitleaks`: シークレットスキャン
- `semgrep`: 静的解析
- `zizmor`: Actions の静的解析
- `lockfile`: `actions.lock` の検証
- `dependency-validation`: ロックファイルの整合性、ツールの起動、自動マージのガードのテスト

Dependabot の PR でもセキュリティスキャンを省略しません。
機能テストは含まれないため、プロジェクト固有のテストは別途追加してください。
追加した必須ジョブは、集約ジョブの `needs` にも含めてください。

## セキュリティスキャナの版管理

セキュリティスキャナの版は `.pre-commit-config.yaml` を正とします。
CI（`.github/workflows/security-scan.yml`）は同じ版を使います。
Semgrep は同じ版の公式コンテナを digest 付きで指定します。
gitleaks は `GITLEAKS_VERSION` で指定し、zizmor は zizmor-action の `version` で指定します。
zizmor-action の `version` の既定値は `latest` で固定されないため、版を明示しています。

`.github/tests/test_security_scanner_versions.py`（`bun run test` で実行）が、CI と pre-commit の版の一致と Semgrep の引数の一致を検査します。
あわせて、フックの `rev` がコミット SHA と `# frozen: vX.Y.Z` コメントで固定されていることも検査します。

Dependabot の pre-commit 更新は `.pre-commit-config.yaml` だけを更新します。
そのため Semgrep、gitleaks、zizmor の更新 PR ではこのテストが失敗し、必須 CI `dependency-update-ci` が失敗して自動マージされません。
所有者が CI 側の版（Semgrep はコンテナの digest も）を同じ版に合わせてからマージしてください。
Dependabot 以外のコミットが入った PR は自動マージの対象外になるため、手動でマージします。

## Action の固定（actions.lock）

ワークフローの Action（`uses:`）はリリースタグ（例: `actions/checkout@v7.0.1`）で参照し、実行するコミットは `.github/workflows/actions.lock` で固定します。
`actions.lock` は GitHub CLI 拡張機能 `gh-actions-lock`（`gh extension install github/gh-actions-lock` で導入）の `gh actions-lock` が生成するため、手で編集しません。
`security-scan.yml` と `dependabot-auto-merge.yml` の 2 つのワークフローを登録しています。

各依存について `ref`、`commit`、`owner_id` と `repo_id`、composite action が使う間接依存（現在は `zizmor-action` が使う `github/codeql-action`）を記録します。
詳細は GitHub 公式ドキュメントの [Workflow dependency lockfiles](https://docs.github.com/en/actions/concepts/security/workflow-dependency-lockfiles) と [Locking workflow dependencies](https://docs.github.com/en/actions/how-tos/secure-your-work/lock-workflow-dependencies) を参照してください。

### 更新手順と差分の確認

ワークフローや `uses:` を追加・変更したら `gh actions-lock` を実行し、`.github/workflows/` をまとめてコミットします。
Dependabot が登録済みワークフローの Action を更新する PR では、対応するロックファイルのエントリも同じ PR で再生成されます。

差分の確認では、`commit` の変化はコードの変更として確認します。
`owner_id` や `repo_id` の変化は別のリポジトリへの差し替えの可能性があるため、マージ前に調査してください。

タグが上流で移動した場合は `gh actions-lock --relock` を使います。
履歴の書き換えでコミットが到達できなくなった場合は、上流の履歴を人が確認したうえで `gh actions-lock --accept-moved` を使います。
`--accept-moved` を自動化で使うことはありません。

### 検証と対象外の範囲

CI の `lockfile` ジョブは、`github/gh-actions-lock@verify/v0.5.1` で `gh actions-lock --verify` を実行します。
これにより、ロックファイルとワークフローの一致と、ロックしたコミットが上流で有効かを検証します。

`.github/tests/test_actions_lock.py`（`bun run test` で実行）はオフラインで以下を検査します。

- 全ワークフローの `uses:` がロックファイルに記録されているか。
- 各依存に `commit` とリポジトリ ID があるか。
- 他リポジトリの reusable workflow 呼び出し（`jobs.<id>.uses`）がフルコミット SHA で参照されているか。

reusable workflow 呼び出しとコンテナイメージはロックファイルの対象外です。
Semgrep のコンテナは引き続き digest で固定します。

### スキャナと許可リストの注意点

Semgrep の Community ルール `github-actions-mutable-action-tag` はロックファイルを読めず、ロック済みのタグ参照も報告します。
そのため CI と pre-commit の Semgrep では `--exclude-rule` によりこのルールだけを除外しています（[semgrep/semgrep-rules#4132](https://github.com/semgrep/semgrep-rules/issues/4132)）。
zizmor はロックファイルを認識するため、ロック済みワークフローのタグ参照を `unpinned-uses` として報告しません。

Action の利用を許可リストで制限している場合、登録済みワークフローでは許可リストがタグではなくロックしたコミット SHA で照合されます。
タグで書いた許可項目は一致しなくなるため、ワイルドカードか完全な SHA を指定してください。

## GitHub 側の設定

リポジトリの設定は、テンプレートから作成したリポジトリには引き継がれません。
新しいリポジトリでは、所有者が以下を設定してください。

1. 所有者以外に Write 以上の権限がないことを確認する。Settings の Collaborators、Deploy keys、GitHub Apps も確認する。
2. Settings → Actions → General で、既定の Workflow permissions を読み取り専用にする。
3. Settings → General で、Allow auto-merge と Allow squash merging を有効にする。
4. main への変更に PR を必須とする Ruleset を設定する。
5. 必須 CI 用の Ruleset を、次のコマンドで追加する。

   ```bash
   gh api --method POST repos/OWNER/REPO/rulesets \
     --input .github/rulesets/dependency-update-ci.json
   ```

必須 CI 用の Ruleset にはバイパス対象を設定しません。
既存の `dont-push-main` Ruleset は変更せず、両方を適用します。
必須チェックの発行元は GitHub Actions App（ID: `15368`）に限定しています。

設定は GitHub.com の main ブランチを対象としています。
同名 Ruleset がある場合は重複作成せず、既存 Ruleset を更新してください。
新しい必須チェックがない PR は、この設定を追加した時点からマージできなくなります。
導入 PR 自体で `dependency-update-ci` を成功させてから、main にマージしてください。
マージ後、Dependabot の PR で CI と自動マージの動作を確認します。

既存のレビュー必須ルールは解除しません。
CODEOWNERS などによる承認が必要な場合は、その条件も満たしてからマージされます。

## ローカルでの検証

```bash
uv run --no-project --with pyyaml==6.0.3 python -B -m unittest discover -s .github/tests -v
uvx zizmor --persona pedantic .github/workflows
```

テストは `gh` をモック化するため、GitHub の認証情報やリポジトリ設定を変更しません。
Bash と jq が必要です。
