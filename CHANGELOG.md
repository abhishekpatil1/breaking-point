# Changelog

All notable changes to **Torr** are documented here.

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Update `[Unreleased]` in the same branch/PR as any user-visible change.

## [Unreleased]

### Added
- Live `ratatui` terminal dashboard during interactive `torr load` runs (`LoadSnapshot` progress updates, throughput sparkline, latency quantiles, status breakdown, and live Trust Score) with automatic disable on non-TTY / `--json` / `--no-tui`.
- Multi-step flow specs (`*.flow.yaml` in `crates/torr-spec`), `with:` request overrides, response variable `extract:` propagation, and CEL assertion execution in `torr run`.
- `GET`/`POST /echo` inspection endpoint in `crates/torr-testbench` and sample multi-step workflow `examples/demo/flows/httpbin-chain.flow.yaml`.
- `crates/torr-expr` compile-once CEL assertion and extraction engine exposing `{ res, vars, env }` and `regex`/`size`/`contains` helpers without leaking runtime CEL types.
- `crates/torr-testbench` deterministic HTTP calibration server (`axum`) with configurable base latency and periodic stall injection.
- Open-loop arrival-rate load executor (`torr load --rate <RPS> [--max-vus <N>]`, `constant-arrival-rate`) with coordinated-omission (`done - intended_start`) accounting, generator Trust Score (`green`/`amber`/`red`), and `co_accuracy` calibration tests.
- `crates/torr-metrics` HDR histogram wrapper (`LatencyHistogram`, additive merging, `LoadSummary` JSON output).
- `crates/torr-load` closed-loop load engine (`run_closed_loop`, connection pooling, `mpsc` metric aggregation, `CancellationToken` graceful stop) and `torr load` CLI command (`examples/demo/load/smoke.load.yaml`).
- Cargo workspace layout with `crates/torr-spec` (`torr.yaml`, `*.env.yaml`, `*.req.yaml`, `*.load.yaml`, strict `deny_unknown_fields` + `x-*` preservation, layered `{{ var }}` & `secret://env/` resolution) and `bins/torr`.
- Declarative functional execution command `torr run <file.req.yaml> [--env <name>] [--var KEY=VALUE] [--json]` with status, header, JSONPath body, and expression assertions.
- Demo workspace under `examples/demo/`.
- Git tracking workflow: `.gitmessage` commit template, `CONTRIBUTING.md`, `AGENTS.md`, and `.github/pull_request_template.md`.

### Changed
- Converted root package into a production Cargo workspace (`bins/torr`, `crates/torr-spec`) and removed Stage 1 tutorial placeholders.

### Fixed

---

## [0.1.0-dev] - 2026-12-06

### Added
- Initial Rust CLI (`torr send`) with `clap`, `reqwest`, `tokio`, and `serde_json` (`Cargo.toml`, `src/main.rs`).
- High-Level Design (`docs/03-hld.md`) and `v0.1` declarative spec format (`docs/04-spec.md`).
