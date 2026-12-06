# Torr

An open-source, Rust-powered, AI-native platform unifying **API exploration, functional/flow testing, and trustworthy load & performance analysis** on **one Git-native declarative format** — built for solo backend developers, QA teams, SREs, AI coding agents, and self-hosted enterprise security teams.

---

## Quickstart (Early CLI)

```bash
# Run tests
cargo test

# Send an HTTP request
cargo run -- send GET https://httpbin.org/get -H "X-Test: torr"

# Send a POST request with a JSON body
cargo run -- send POST https://httpbin.org/post -H "Content-Type: application/json" -d '{"hello":"torr"}'
```

---

## Documentation

| Document | What it covers |
|---|---|
| [High-Level Design (HLD)](./docs/03-hld.md) | Quality attributes, system context, single-binary architecture, deployment topologies, Git-vs-DB source-of-truth rules, AI & OTel correlation, and security model |
| [Spec Format (`v0.1` draft)](./docs/04-spec.md) | Workspace layout, `torr.yaml`, environments & `secret://` URIs, variable precedence, CEL assertions, `*.req.yaml`, `*.flow.yaml`, `*.load.yaml`, and `policy.yaml` guardrails |

---

## Core Design at a Glance

```mermaid
flowchart LR
    REQ["1. Explore in UI or paste cURL (*.req.yaml)"] --> FLOW["2. Chain & assert declaratively with CEL (*.flow.yaml)"]
    FLOW --> LOAD["3. Promote in 1 click to CO-accurate load test (*.load.yaml)"]
    LOAD --> WHY["4. Correlate p99 spikes to OTel traces & PromQL metrics"]
    WHY --> GATE["5. Gate PRs & coding agents safely via CLI / MCP + Policy"]
```

1. **One plain-text artifact, zero rewrites:** Requests live as clean, comment-preserving YAML files in Git and run directly as functional suites, high-concurrency load tests, CI regression gates, and MCP agent tools.
2. **Numbers engineers can trust:** Sharded Rust `hyper` engine with open-loop arrival scheduling, coordinated-omission correction, exact additive HDR histograms, statistical block-bootstrap baseline diffs, and a **Trust Score** that detects load-generator saturation.
3. **Sovereign AI & Agent Guardrails:** Works offline or against on-prem Ollama/vLLM/Bedrock with structural secret redaction before any prompt leaves the process, while `policy.yaml` prevents coding agents from accidentally load-testing production.
4. **Frictionless self-hosting:** Single static binary locally; `docker compose up` with PostgreSQL (or SQLite), OIDC SSO, RBAC, envelope-encrypted secrets, SSRF egress protection, and tamper-evident audit logs included under [Apache-2.0](./LICENSE).
