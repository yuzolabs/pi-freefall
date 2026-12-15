---
name: pr-description
description: >-
  Generate a pull request description file (pr.md) based on the git diff since
  the branch diverged from the base branch. Use when the user asks to
  "write a PR description", "create PR description", "PRの説明文を書いて",
  "PR descriptionを作って", or any similar request to document what changes were
  made in this branch.
---

# PR Description

Generate `pr.md` from the current branch's git diff.

## Workflow

### Step 1: Determine base branch

```bash
# Find the base branch (fallback to main if unavailable)
BASE_BRANCH=$(git symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null | sed 's|^origin/||')
BASE_BRANCH=${BASE_BRANCH:-main}
```

### Step 2: Check working tree and get diff since branch diverged

```bash
# Check uncommitted changes to distinguish them from committed changes
git status --short

# Get the merge-base commit (where this branch diverged from base)
BASE=$(git merge-base HEAD "origin/$BASE_BRANCH")

# Full diff of all changed files
git diff "$BASE" HEAD

# Summary of changed files
git diff "$BASE" HEAD --stat

# List of commits on this branch
git log "$BASE"..HEAD --oneline
```

### Step 3: Write pr.md

Using the diff and commit log, generate `pr.md` in the project root (ignored by `.gitignore`).

**Template structure**:

```markdown
<!-- PR Title -->
## Summary
<!-- Background, purpose, and overview of the PR -->

## Changes
<!-- What was done in this PR? -->

## Notes
<!-- Information for reviewers, notes to keep, and reference links -->
```

- The **first line** must be the PR title (concise, imperative, in English).
- **Summary**: Explain the background and purpose — *why* this PR exists.
- **Changes**: Concrete list of what was modified/added/removed — *what* was done.
- **Notes**: Anything relevant for reviewers (e.g., design decisions, caveats, links to issues).

### Step 4: Validate pr.md

Run markdown lint on `pr.md`:

```bash
bunx --no-install markdownlint-cli2 "pr.md"
```

## Rules

- Output language: **English**.
- Do NOT include any diff output, raw git content, or code snippets in pr.md unless they aid understanding.
- Keep the PR title on the first line, not inside a heading.
- If the base branch cannot be determined automatically, assume `main`.
