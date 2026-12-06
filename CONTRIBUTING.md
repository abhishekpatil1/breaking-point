# Contributing to Torr

Thanks for contributing to **Torr**! We keep Git history clean, readable, and easy to navigate for both human contributors and AI coding agents.

---

## 1. Branching Strategy

- **`main` is always green:** Every commit on `main` must compile cleanly and pass `cargo test` and `cargo clippy`. Do not commit half-finished WIP directly to `main`.
- **Short-lived branches:** Create a branch from `main` for every change and delete it after merging.

| Prefix | Use for | Example |
|---|---|---|
| `stage/<N>-<slug>` | Milestone / stage deliverables | `stage/2-yaml-spec-loader` |
| `feat/<scope>-<slug>` | Standalone feature or crate slice | `feat/cli-headers` |
| `fix/<scope>-<slug>` | Bug fix | `fix/load-timer-drift` |
| `spike/<id>-<slug>` | Exploratory PoC (not merged as-is) | `spike/s1-hyper-shards` |
| `docs/<slug>` | Documentation updates | `docs/spec-env-precedence` |
| `chore/<slug>` | Tooling, deps, CI, housekeeping | `chore/ci-matrix` |

---

## 2. Commit Message Format

We use [Conventional Commits](https://www.conventionalcommits.org/) with structured Git trailers.

```text
<type>(<scope>): <imperative summary, <= 72 chars>

- Why this change was made
- Key behavioral or structural changes

Stage: 2
Ref: docs/04-spec.md
Agent: neon
```

- **Types:** `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `chore`, `ci`
- **Scopes:** `cli`, `spec`, `fmt`, `expr`, `runner`, `load`, `metrics`, `mcp`, `ui`, `server`, `docs`, `ci`
- **Trailers:**
  - `Stage: <N>` — roadmap stage number (when applicable).
  - `Ref: <path or #issue>` — spec section, design doc, or issue link (optional).
  - `Agent: <name>` — provenance when AI-assisted or orchestrated, e.g. `Agent: neon` or `Agent: neon (worker: qwen3.5:9b)` (omit for human-only commits).

Enable the repository commit template locally:

```bash
git config commit.template .gitmessage
```

---

## 3. Merging to `main`

- **Squash-merge by default:** Squash noisy or iterative branches into **1 atomic, reviewable commit** on `main` following the format above.
- **Rebase / fast-forward:** Only when a branch already consists of 2–4 clean, self-contained, independently buildable commits.

---

## 4. Checkpoints, Tags & Changelog

- **Changelog:** Update `CHANGELOG.md` under `[Unreleased]` in the same branch/PR for any user-visible change.
- **Tags:** Mark completed stages with annotated tags (`stage-1`, `stage-2`, ...) and releases with SemVer (`v0.1.0-alpha.1`, `v0.1.0`, ...):
  ```bash
  git tag -a stage-2 -m "Stage 2: YAML request & env file loader"
  ```

---

## 5. Pre-Merge Checks

Before opening a PR or merging to `main`, run:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

---

## 6. Useful Git Queries

```bash
git lg                         # Compact visual branch/commit graph (if alias configured)
git stage-log 2                # Commits tagged with Stage: 2
git agent-log                  # Commits with an Agent: trailer
git diff stage-1..stage-2 --stat
```
