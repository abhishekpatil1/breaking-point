# Changelog

All notable changes to **Torr** are documented here.

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Update `[Unreleased]` in the same branch/PR as any user-visible change.

## [Unreleased]

### Added
- Git tracking workflow: `.gitmessage` commit template, `CONTRIBUTING.md`, `AGENTS.md`, and `.github/pull_request_template.md`.

### Changed

### Fixed

---

## [0.1.0-dev] - 2026-12-06

### Added
- Initial Rust CLI (`torr send`) with `clap`, `reqwest`, `tokio`, and `serde_json` (`Cargo.toml`, `src/main.rs`).
- High-Level Design (`docs/03-hld.md`) and `v0.1` declarative spec format (`docs/04-spec.md`).
