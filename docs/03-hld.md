# 03 — High-Level Design (HLD)

> Scope: system shape, major components, deployment topologies, data ownership, key flows, security architecture and technology choices.
> The file format specification is in [04-spec.md](./04-spec.md).

---

## 1. Architectural drivers

### 1.1 Quality attributes (ranked)

| # | Attribute | Concrete requirement |
|---|---|---|
| Q1 | **Measurement correctness** | CO-corrected latencies; HDR histograms (1 µs – 60 s, 3 significant digits); generator self-overhead < 50 µs per request at p99; the generator detects and reports when it is itself saturated |
| Q2 | **Performance of the generator** | ≥ 100k RPS keep-alive GET on 8 cores; < 64 KB RAM per declarative virtual user (VU); linear scaling with cores up to NIC limits |
| Q3 | **Security & sovereignty** | Zero telemetry by default, air-gap capable, egress policy, secrets never written to git or logs, signed releases |
| Q4 | **Simplicity of adoption** | One static binary per OS; `torr` with no args opens the UI; no account; `docker compose up` for teams |
| Q5 | **Agent-friendliness** | Every capability reachable via CLI (stable JSON) and MCP; deterministic exit codes; token-efficient output |
| Q6 | **Git-friendliness** | Human-readable, diff-stable, comment-preserving files; one entity per file |
| Q7 | **Extensibility** | Stable internal traits for protocols, auth, importers, reporters, secret providers and LLM providers; WASM plugins later |
| Q8 | **Portability** | Linux/macOS/Windows on x86_64 and aarch64; container images (distroless) |

### 1.2 Constraints
- Language: **Rust** (stable toolchain, MSRV pinned, edition 2024).
- License: [Apache-2.0](../LICENSE), so no GPL/AGPL dependencies.
- Small core team (2–3 engineers at first), which favours a **modular monolith** over microservices.

### 1.3 Key architectural principles
1. **One engine, many faces.** CLI, web UI, desktop, MCP, CI and the team server all call the *same* `torr-core` services. No feature exists in only one interface.
2. **Files are the API.** Definitions are plain files. The UI and AI are editors of those files, not owners of hidden state.
3. **Compile before you run.** Specs are parsed, validated and *compiled* into an immutable execution plan (pre-parsed templates, pre-compiled CEL, interned metric keys) so the hot path does no parsing or string hashing.
4. **Policy at the core, not at the edge.** Target allowlists, load budgets and approvals are enforced inside the execution service, so every caller (UI, CLI, MCP, AI, scheduler) is covered.
5. **Deterministic first, AI second.** Every AI feature produces a reviewable artefact (a file diff or a report with cited data). Deterministic generators run before the LLM.

---

## 2. System context (C4 level 1)

```mermaid
flowchart LR
    dev["Backend developer"]
    qa["QA engineer"]
    sre["Perf / SRE"]
    agent["AI coding agent (Claude Code, Cursor, Codex...)"]
    admin["Security / platform admin"]
    ci["CI system (GitHub Actions, GitLab, Jenkins)"]

    torr(("Torr"))

    sut["System under test (local or remote APIs)"]
    git["Git repository"]
    llm["LLM provider (Ollama / vLLM / OpenAI-compatible / Bedrock)"]
    otel["Observability backend (OTel collector, Tempo/Jaeger, Prometheus)"]
    idp["Identity provider (OIDC)"]
    vault["Secret manager (Vault, AWS SM, OS keychain)"]

    dev --> torr
    qa --> torr
    sre --> torr
    agent -->|"MCP / CLI"| torr
    admin --> torr
    ci -->|"CLI"| torr

    torr -->|"HTTP/gRPC/WS load + tests"| sut
    torr <-->|"read/write spec files"| git
    torr -->|"prompts (redacted)"| llm
    torr -->|"query traces/metrics"| otel
    torr -->|"SSO"| idp
    torr -->|"resolve secrets"| vault
```

---

## 3. Container view (C4 level 2): one binary, several modes

Torr ships as a single executable, `torr`. Subcommands activate different *modes*, and all of them link the same core library.

```mermaid
flowchart TB
    subgraph BIN["torr binary"]
        direction TB
        CLI["CLI frontend (clap, ratatui live view)"]
        MCP["MCP server (stdio / streamable HTTP)"]
        API["HTTP API + SSE (axum) + embedded Web UI assets"]
        WRK["Worker agent (distributed load)"]

        subgraph CORE["torr-core (library)"]
            direction TB
            WS["Workspace service: load, validate, watch, edit files"]
            CMP["Compiler: spec to execution plan"]
            POL["Policy engine"]
            RUN["Functional runner"]
            LOAD["Load engine (sharded, thread-per-core)"]
            MET["Metrics: HDR, intervals, thresholds, stats"]
            PROTO["Protocol layer: HTTP/1.1, HTTP/2, gRPC, WS, SSE"]
            SEC["Secrets + Auth providers"]
            AI["AI service: providers, redaction, tool registry"]
            IMP["Importers / exporters"]
            STO["Store: runs, baselines, history"]
        end

        CLI --> CORE
        MCP --> CORE
        API --> CORE
        WRK --> CORE
    end

    UI["Web UI (React SPA)"] -->|"REST + SSE"| API
    DESK["Desktop app (Tauri shell)"] -->|"embeds"| UI
    STO --> DB[("SQLite (local) / PostgreSQL (team)")]
    STO --> OBJ[("Run artefacts: filesystem / S3-compatible")]
```

### 3.1 Modes

| Command | Mode | Typical user | Listens on | Storage |
|---|---|---|---|---|
| `torr` / `torr ui` | Local UI server, opens the browser | Solo dev, QA | `127.0.0.1:<random>` + token | `.torr/` in workspace + `~/.local/share/torr/torr.db` (SQLite) |
| `torr send / run / load / ci` | One-shot CLI | Dev, CI, agents | — | Same as above, or `--no-store` |
| `torr mcp` | MCP server over stdio | Coding agents | stdio (or `--http 127.0.0.1:port`) | Same as local |
| `torr server` | Team server | Teams, on-prem | `0.0.0.0:8080` (TLS via reverse proxy or built-in rustls) | PostgreSQL (or SQLite for ≤ ~20 users) + object store |
| `torr worker --controller URL` | Distributed load agent | Perf teams | outbound gRPC only | none (stateless) |
| Desktop app | Tauri shell around the local UI | Devs who want a native app | in-process | same as local |

**Why a single binary?** It's one artefact to sign, scan and ship, which suits air-gapped installs, and the CLI, UI and server can't drift apart in behaviour. Cargo feature flags allow slimmer builds (e.g. `torr-worker` without UI assets) if size matters.

---

## 4. Deployment topologies

```mermaid
flowchart LR
    subgraph T1["T1: Solo / local"]
        A1["torr ui or desktop"] --> S1["localhost APIs"]
    end
    subgraph T2["T2: CI"]
        A2["torr ci in runner"] --> S2["ephemeral env / docker compose"]
        A2 --> R2["PR comment + JUnit + baseline artifact"]
    end
    subgraph T3["T3: Team on-prem"]
        U3["Browsers"] --> P3["Reverse proxy (TLS)"] --> V3["torr server"]
        V3 --> PG3[("PostgreSQL")]
        V3 --> OB3[("S3 / MinIO / FS")]
        V3 --> IDP3["OIDC IdP"]
        V3 --> L3["Private LLM"]
    end
    subgraph T4["T4: Distributed load"]
        C4["torr server (controller)"] <-->|"gRPC mTLS"| W4a["worker 1"]
        C4 <-->|"gRPC mTLS"| W4b["worker N"]
        W4a --> S4["Target"]
        W4b --> S4
    end
```

| Topology | Packaging |
|---|---|
| T1 | Homebrew, scoop, winget, `.deb/.rpm`, `cargo binstall`, Tauri installers |
| T2 | `ghcr.io/torr/torr` (distroless), GitHub Action `torr/action`, GitLab CI template |
| T3 | `docker-compose.yml` (torr + postgres + minio, optional), Helm chart, systemd unit, offline tarball bundle with SBOM |
| T4 | Same image, `torr worker`. Helm sub-chart with HPA; bare-metal via systemd |

---

## 5. Data ownership and source of truth (resolves I6)

This is the most important structural decision in the HLD.

| Data | Source of truth | Local mode | Team mode |
|---|---|---|---|
| Requests, flows, load profiles, environments (non-secret), policies-as-code | **Git (files)** | Workspace dir | Git repo. The server **mirrors** it (read) and can write via branch/commit/PR |
| Secrets | **Secret provider** | OS keychain / `.torr/secrets.local` (git-ignored, encrypted) | Server vault (envelope-encrypted) or external Vault/AWS SM |
| Run results, histograms, baselines | **Store** | SQLite + `.torr/runs/` | PostgreSQL + object store |
| Users, teams, roles, tokens, audit | **Server DB** | n/a | PostgreSQL |
| Org-level policies (guardrails) | **Server DB** (overrides repo policy) | `~/.config/torr/policy.yaml` | Server; repo policy can only *tighten* it, never loosen it |
| AI conversation and prompt audit | **Store** | SQLite (optional) | PostgreSQL |

**Rules**
1. The server never holds an *edited* copy of a definition that isn't in git. UI edits in team mode become commits on a branch (Phase 3, "git-mirror workspaces").
2. Results reference definitions by **content hash + git commit**, so every run is reproducible and comparable.
3. Effective policy = `org policy ∩ workspace policy ∩ environment policy`, meaning the most restrictive value wins.

---

## 6. Key runtime flows

### 6.1 Explore: send a single request from the UI

```mermaid
sequenceDiagram
    participant UI as Web UI
    participant API as API (axum)
    participant WS as Workspace svc
    participant POL as Policy
    participant RUN as Runner
    participant P as Protocol (HTTP)
    participant T as Target API
    UI->>API: POST /api/v1/execute {requestRef or inline, env}
    API->>WS: resolve file + env + secrets refs
    WS->>RUN: compiled request
    RUN->>POL: check(target, method, caller=ui)
    POL-->>RUN: allow
    RUN->>P: send (instrumented connector)
    P->>T: HTTP request (+traceparent)
    T-->>P: response
    P-->>RUN: response + timings (dns/connect/tls/ttfb/download)
    RUN-->>API: result (assertions, extracted vars)
    API-->>UI: 200 result, history entry stored
```

### 6.2 Load run (local)

```mermaid
sequenceDiagram
    participant C as Caller (UI/CLI/MCP)
    participant E as Execution svc
    participant POL as Policy
    participant CMP as Compiler
    participant CO as Load coordinator
    participant SH as Shards (1 per core)
    participant AG as Aggregator
    participant ST as Store
    C->>E: start_load(profile, env)
    E->>POL: check(targets, rate, vus, duration, caller)
    alt requires approval (e.g. agent caller)
        POL-->>C: approval_required(id)
    end
    E->>CMP: compile(profile) to ExecutionPlan
    E->>CO: run(plan)
    CO->>SH: Start(plan slice per shard)
    loop every 1s
        SH->>AG: IntervalReport (swapped HDR buffers, counters)
        AG->>C: live snapshot (SSE / TUI / MCP progress)
        AG->>AG: evaluate thresholds, saturation detector
    end
    AG-->>CO: abort if abortOnFail threshold breached
    CO->>SH: Stop (graceful)
    AG->>ST: summary.json, intervals, hlog histograms
    E-->>C: RunResult (verdict, trust score, compare vs baseline)
```

### 6.3 Agent workflow over MCP

```mermaid
sequenceDiagram
    participant A as Coding agent
    participant M as torr mcp
    participant CORE as torr-core
    A->>M: tools/call run_suite {path: "flows/orders"}
    M->>CORE: run (caller=agent, policy=agent profile)
    CORE-->>M: compact result (3 failed, diffs)
    M-->>A: structured result + short text summary
    A->>A: edits code, restarts dev server
    A->>M: tools/call run_load {profile:"smoke", compare:"baseline:main"}
    M->>CORE: policy: loopback target, rate within agent budget
    CORE-->>M: progress notifications ... final verdict
    M-->>A: p95 +4% (not significant), errors 0, trust: green
```

### 6.4 CI regression gate

1. `torr ci --suite flows/ --load load/smoke.load.yaml --baseline main` runs inside the pipeline against an ephemeral environment.
2. The baseline is fetched from the team server (`/api/v1/baselines/main`) or from a CI artefact/cache (`.torr/baselines/main.json`).
3. Outputs: JUnit XML (functional), `summary.json`, and a Markdown PR comment (regression table + trust score).
4. Exit code reflects functional failures, threshold breaches and *significant* regressions (LLD §12.3).

---

## 7. AI architecture

```mermaid
flowchart LR
    subgraph Callers
        UIA["UI assistant panel"]
        CLIA["torr ai ... (CLI)"]
        EXT["External agents via MCP"]
    end
    subgraph AISVC["AI service"]
        ORCH["Task orchestrators: gen-tests, explain-failure, analyze-load, convert-script"]
        RED["Redaction + placeholder vault"]
        PROV["LLM provider adapters"]
    end
    REG["Tool registry (single source)"]
    CORE2["torr-core services"]

    UIA --> ORCH
    CLIA --> ORCH
    ORCH --> RED --> PROV --> LLMX["LLM endpoint"]
    ORCH -->|"tool calls"| REG
    EXT -->|"MCP tools/call"| REG
    REG --> CORE2
```

**Design decisions**
- **One tool registry** backs both the internal assistant and the MCP server. Tools are defined once with JSON Schemas (generated via `schemars`), and policy is applied inside the tools.
- **Internal assistant is optional.** Many users will rely on their own coding agent via MCP. The internal orchestrators exist for UI users and for tasks that need deterministic pre/post-processing (test generation, load analysis).
- **Redaction is structural, not just regex.** Torr *knows* which values are secrets (they came from secret refs), so it replaces them with placeholders such as `«secret:api_key»` before any prompt leaves the process, and re-substitutes them locally when the AI proposes a request.
- **Provider modes per workspace:** `off` | `local-only` (provider host must be loopback/private CIDR) | `allowed` (any configured provider). Org policy can force `local-only`.
- **Grounded analysis.** Load analysis never sends raw data dumps. The LLM calls tools such as `get_timeseries`, `get_slowest_exemplars` and `get_trace`, and must cite the data points it used.

---

## 8. Security architecture

### 8.1 Threat model (STRIDE, condensed)

| Threat | Vector | Control |
|---|---|---|
| **Spoofing** | Malicious web page drives the local UI server (CSRF / DNS rebinding) | Loopback bind, per-launch random token (URL fragment → cookie, `SameSite=Strict`), strict `Host` + `Origin` checks, no CORS |
| **Spoofing** | Stolen API tokens on the team server | Hashed tokens (argon2/sha-256 + prefix), scoped (`run:staging`), expiry, last-used tracking |
| **Tampering** | Malicious collection file (imported from the internet) | Scripts sandboxed (QuickJS: no fs/net, memory/time limits); imported files flagged *untrusted* until the user accepts them; no auto-run on open |
| **Repudiation** | Who ran a load test against staging? | Append-only, hash-chained audit log of runs, policy decisions, approvals, secret access and AI prompts |
| **Info disclosure** | Secrets in git / logs / results / AI prompts | Secret refs only in files; output scrubber masks known secret values in stored responses and logs; AI redaction; secrets write-only via API |
| **Info disclosure** | **SSRF** via server-side execution | **Egress guard**: resolve → validate every IP → connect to the validated IP (no rebinding gap); deny link-local/metadata (`169.254.0.0/16`, `fd00:ec2::254`, …) by default; per-workspace CIDR allow/deny; redirects re-validated |
| **DoS** | Accidental or malicious load against third parties / prod | Load policies: target allowlist, RPS/VU/duration caps, protected environments, approval flow; default for agents = loopback/private only |
| **Elevation** | Plugin or script escapes the sandbox | QuickJS with no native bindings except the curated API; WASM plugins with WASI capabilities granted explicitly; Phase 3 option to run scripts in a separate process |

### 8.2 Security features by edition

| Feature | Local | Team server (OSS) |
|---|---|---|
| Loopback-only + token | ✅ | n/a |
| TLS | n/a | ✅ built-in rustls (or terminate at proxy) |
| AuthN | n/a | Local accounts (argon2id) + **OIDC** (+ PKCE) |
| AuthZ | n/a | RBAC: owner / admin / editor / runner / viewer, env-scoped grants |
| Secrets | OS keychain, encrypted local file | Envelope encryption (AES-256-GCM DEKs, KEK from file/env/KMS/Vault transit); external Vault / AWS SM / Azure KV / GCP SM providers |
| Policies & guardrails | ✅ | ✅ org-level, non-overridable |
| Audit log | local run history | ✅ hash-chained, export to JSONL/syslog |
| Egress guard | off by default (dev needs localhost), configurable | **on by default** |
| Air-gapped | ✅ | ✅ (offline bundle, no update checks, no telemetry) |

### 8.3 Supply chain
Reproducible release builds in CI; `cargo-deny` (licences, advisories, duplicate crates) and `cargo-audit`; CycloneDX SBOM per artefact; Sigstore/cosign signatures plus SLSA provenance; distroless non-root container images; `SECURITY.md` with a 90-day disclosure policy.

---

## 9. Performance-analysis architecture (G6: "why is it slow?")

```mermaid
flowchart LR
    GEN["Load engine"] -->|"inject traceparent (sampled ids)"| SUT2["Target service"]
    SUT2 -->|"spans"| COL["OTel collector"] --> TB["Tempo / Jaeger"]
    SUT2 -->|"metrics"| PR["Prometheus"]
    GEN -->|"exemplars: slowest N requests per interval with trace_id"| STO2["Run store"]
    ANA["Report / AI analyzer"] --> STO2
    ANA -->|"query by trace_id"| TB
    ANA -->|"PromQL range queries during run window"| PR
```

- Every request carries a `traceparent` header. The generator keeps **exemplars** (the slowest K requests per interval per endpoint, with their trace IDs and timings).
- Optional **server metric overlays**: the user configures PromQL queries (CPU, DB pool usage, GC pauses) in the load profile. Torr pulls them for the run window and plots them next to the latency curves.
- The report links a latency spike → exemplar → trace → slow span. The AI analyzer automates the same walk.

---

## 10. Technology choices

| Concern | Choice | Alternatives considered | Why |
|---|---|---|---|
| Async runtime | **tokio** (current-thread runtime per shard + multi-thread control plane) | glommio/monoio (io_uring) | Ecosystem (hyper, tonic, axum); portable to Windows/macOS. io_uring can come later behind a feature |
| HTTP client | **hyper 1.x + hyper-util**, custom connector | reqwest | Need per-phase timing hooks, per-VU connection control, pool policies, no hidden retries |
| TLS | **rustls** (aws-lc-rs provider) | native-tls/OpenSSL | Static binary, FIPS-capable provider, session resumption control |
| HTTP/3 | quinn + h3 (Phase 4) | — | Experimental status |
| gRPC | **tonic** + **prost-reflect** (dynamic messages from `.proto` or server reflection) | codegen | Users bring arbitrary protos at runtime |
| WebSocket / SSE | tokio-tungstenite / custom SSE parser over hyper | — | — |
| Expressions | **CEL** (cel-rust) | Rhai, JSONata, JS | Non-Turing-complete, sandboxed, fast, compile-once; familiar from k8s/Envoy |
| Compat scripting | **QuickJS** via rquickjs | Boa, Deno core (V8) | Small, embeddable, memory limits; V8 too heavy for per-VU contexts |
| Plugins | **wasmtime** + WASM component model (Phase 4) | dylibs | Sandboxed, language-agnostic, stable ABI |
| YAML | span-aware parser (`saphyr` family) + serde layer; format-preserving patcher | serde_yaml (archived) | Need source spans for diagnostics and comment-preserving edits (LLD §9) |
| Histograms | **hdrhistogram** crate + HdrHistogram interval log (`.hlog`) | t-digest, DDSketch | Exactly mergeable, standard log format, constant-time record |
| Web server | **axum** + tower-http, **utoipa** for OpenAPI | actix-web | tower ecosystem, shares tokio |
| DB | **sqlx** with SQLite and PostgreSQL backends | SeaORM, diesel | Compile-checked SQL, async, both backends |
| MCP | **rmcp** (official Rust SDK) | hand-rolled JSON-RPC | Spec-tracking |
| CLI / TUI | clap + **ratatui** | — | Live load dashboard in the terminal (like oha) |
| Diagnostics | **miette** | — | Errors point at the exact YAML line/column |
| Telemetry of Torr itself | tracing + tracing-opentelemetry (server mode, opt-in) | — | — |
| Frontend | React + TypeScript + Vite, TanStack Query, Zustand, CodeMirror 6, **uPlot** (live charts), Radix/shadcn UI | Svelte, Leptos (Rust WASM) | Hiring/contributor pool; uPlot handles 1 Hz × many series cheaply |
| Desktop | **Tauri 2** | Electron | Rust-native, small footprint, shares the core in-process |

---

## 11. Extensibility points (stable traits → WASM later)

| Extension point | Trait (LLD) | Built-ins | Plugin examples |
|---|---|---|---|
| Protocol | `Protocol` | http, grpc, ws, sse, graphql (http) | Kafka, MQTT, SOAP, MCP-as-target |
| Auth | `AuthProvider` | basic, bearer, apikey, oauth2, mtls, sigv4, digest | NTLM, Kerberos, custom HMAC |
| Secret provider | `SecretProvider` | env, keychain, local-encrypted, vault, aws-sm | 1Password, Doppler, Infisical |
| Importer / exporter | `Importer` / `Exporter` | OpenAPI 3.x, Postman v2.1, cURL, HAR, OpenCollection | Insomnia, JMeter, k6 (export) |
| Reporter | `Reporter` | pretty, json, junit, html, markdown | Slack, Allure, InfluxDB |
| LLM provider | `LlmProvider` | openai-compatible, anthropic, bedrock | — |
| Data source | `DataSource` | csv, json, ndjson, generator | SQL query, S3 |

---

## 12. Scalability envelope

| Dimension | Single node (local) | Team server | Distributed |
|---|---|---|---|
| Generator throughput | ~100k–300k RPS (HTTP/1.1 keep-alive, simple GET, 8–16 cores) | same per worker | N × per-worker, merged histograms are exact |
| Concurrent VUs | ~50k declarative, ~5k with JS steps | — | N × |
| Concurrent users of the UI | 1 | ~200 per instance (SQLite ≤ 20) | — |
| Run history | thousands of runs (SQLite) | millions of intervals (Postgres, partitioned by month) | — |
| Live metrics fan-out | 1 Hz × ≤ 500 series | 1 Hz SSE per viewer | controller merges 1 Hz from N workers |

Server HA (multiple `torr server` replicas behind a load balancer) works because job claims go through PostgreSQL `SKIP LOCKED` and live streams through Postgres `LISTEN/NOTIFY` (LLD §7). It's a Phase 3+ item.
