# Agent Instructions

This is a GitHub template repository. Read `README.md` and the relevant config files before changing anything. Agent Skills live under `.agents/skills/`.

## Workflow

- Check `git status` and protect existing uncommitted work.
- Work on a separate branch (`no-commit-to-branch` rejects commits on `main`).
- Read the related implementation, config, and tests first.
- Change only what the task needs; avoid unrelated formatting and dependency changes.
- Review the diff for unintended files and secrets before committing.

## Commands

Setup:

- `bun install --frozen-lockfile`: install Node/Bun dependencies.
- `uv sync --locked`: install Python dependencies.
- `uv run prek install`: install Git hooks.

Verification:

- `bun run check`: runs `lint:md`, `lint:docs`, and `test` in that order.
- `bun run lint:md`: runs markdownlint-cli2 on Markdown files.
- `bun run lint:docs`: runs textlint on `README.md`, `AGENTS.md`, and `docs/**/*.md`.
- `bun run test`: runs Python unittest for workflow guards under `.github/tests`.
- `uv run prek run --all-files`: runs Git hooks on every file (Semgrep fetches `--config auto` rules over the network).
- `uv run prek run --all-files --hook-stage manual`: runs `gitleaks-history` to scan the full Git history for secrets.

## Definition of Done

- `bun run check` succeeds.
- `uv run prek run --files <changed files>` (or `--all-files`) succeeds.
- In the completion report, list the checks that were run and their results. Never report an unrun check as passed; state failures and unverified items explicitly.

## Rules

- Do not weaken checks, thresholds, or lint configuration to make them pass without the requester's approval.
- Do not add or update dependencies (`package.json`, `bun.lock`, `pyproject.toml`, `uv.lock`) without approval.
- Never write credentials or tokens to files, PRs, or logs.
- Agents run directly on the host without a container sandbox (restricted only by Pi permission settings). Do not run destructive commands outside the repository.
- When changing a security scanner version, update `.pre-commit-config.yaml` and `.github/workflows/security-scan.yml` together.
- Workflow actions are referenced by release tags and pinned by `.github/workflows/actions.lock`. After changing workflows or `uses:`, run `gh actions-lock` and commit `.github/workflows/` together. Never edit the lockfile by hand.
- Do not edit the skills copied from upstream (`.agents/skills/agent-browser/` and `.agents/skills/skill-creator/`). Sync them from upstream as described in `README.md`.

## Related Documents

- `README.md`: entry point for humans.
- `docs/dependabot.md`: Dependabot updates and auto-merge.

## Commit

Don't use `git commit --no-verify`.

## Commit Message

Commit messages must be written in **English** and follow the Conventional Commits.

Format:

```
<type>[optional scope]: <description>

[optional body]

[optional footer(s)]
```

- `type`: one of:
  - `feat`, `fix`, `chore`, `docs`
  - `style`, `refactor`, `perf`, `test`
  - `build`, `ci`, `revert`
- `scope`: optional, a noun describing the affected area of the codebase
- `description`: a short summary of the change in the imperative mood (e.g. "add feature", not "added feature")
- `body`: optional, explain *what* and *why* (not *how*), wrap at ~72 characters
- `footer`: optional, e.g. `BREAKING CHANGE: <description>` to note breaking changes, or `Closes #123` for issue references

Examples:

```
feat(api): add endpoint to export user data
```

```
fix: prevent crash on empty input

Closes #42
```

```
refactor(parser)!: rename `parseTokens` to `lex`

BREAKING CHANGE: the public `parseTokens` function is now `lex`.
```
