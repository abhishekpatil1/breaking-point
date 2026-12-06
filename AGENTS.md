# AGENTS.md — Repository & Git Contract for AI Agents

This file defines the working contract for AI orchestrators (such as Neon) and coding agents operating in this repository so that every change stays easy for humans to inspect, review, and trace.

---

## 1. Git Workflow Rules

1. **Never push or commit broken code to `main`.**
   - Do feature, stage, and spike work on a dedicated branch (`stage/<N>-<slug>`, `feat/<scope>-<slug>`, `fix/<scope>-<slug>`, `spike/<id>-<slug>`, `docs/<slug>`, `chore/<slug>`).
   - Keep commits atomic and buildable before merging to `main` (squash noisy iteration commits).
2. **Clean up worktrees and merged branches.**
   - When using git worktrees for parallel tasks, name the branch with the convention above and remove the worktree + branch once merged.
3. **Follow `.gitmessage` and `CONTRIBUTING.md` for every commit.**
   - Subject: `<type>(<scope>): <imperative summary>` (<= 72 chars).
   - Body: concise bullets explaining **why** and **what changed**.
   - Trailers:
     - `Stage: <N>` when working on a stage milestone.
     - `Ref: <doc/issue>` when implementing a spec or resolving an issue.
     - `Agent: <orchestrator>` (e.g., `Agent: neon` or `Agent: neon (worker: <model>)`) to preserve clear provenance.
4. **Keep `CHANGELOG.md` current.**
   - Update `[Unreleased]` in `CHANGELOG.md` in the same branch/PR for any user-visible addition, change, or fix.
5. **Respect `.gitignore` boundaries.**
   - Never force-add (`git add -f`) ignored local planning notes, local scripts, or secret files.

---

## 2. Verification Before Commit / Merge

Run before finalizing a commit or PR:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

If a check cannot be run, state that explicitly in the PR/handoff summary.

---

## 3. Quick Context Files

Read these first to orient quickly without scanning full git history:
- `README.md` — Project overview and quickstart
- `CHANGELOG.md` — Current shipped & unreleased state
- `docs/03-hld.md` — High-Level Design
- `docs/04-spec.md` — Declarative YAML spec (`v0.1`)
