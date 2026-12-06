# 04 — Torr Spec Format (v0.1 draft)

> Status: **draft for Phase 0 validation**. The request model is intended to **map losslessly to OpenCollection** (Bruno's open YAML spec). Field-by-field mapping is a Phase 0 task (see §12), so names here may change to match it.
> Machine-readable JSON Schemas are generated from the Rust types (`torr-spec` + `schemars`) and published at `schemas/v0.1/*.json`. Editors get completion via the `# yaml-language-server: $schema=` header.

---

## 1. Design principles

1. **One entity per file**, so diffs stay small, merge conflicts are rare, and agents can edit one file without reading the whole workspace.
2. **Declarative first.** 95% of tests need no code: templates, CEL assertions and extractors. JS is an explicit, badge-marked escape hatch.
3. **Same artefact everywhere.** A `request` or `flow` runs as-is in the UI, in a suite, under load, in CI and via MCP.
4. **Secrets are never values, only references.**
5. **Stable and versioned.** Every file has `torr: "0.1"` and a `kind`. Unknown fields are errors (catches typos), except under `x-*` keys (extensions).
6. **Canonical formatting.** `torr fmt` produces a canonical key order, so UI and AI edits produce minimal, predictable diffs.

---

## 2. Workspace layout

```
my-service/
├── torr.yaml                     # workspace manifest (required, marks the root)
├── environments/
│   ├── local.env.yaml
│   ├── staging.env.yaml
│   └── prod.env.yaml             # protected: load forbidden by policy
├── requests/
│   └── users/
│       ├── _folder.yaml          # folder defaults (auth, headers, base path)
│       ├── create-user.req.yaml
│       ├── create-user.body.json # optional sidecar body (large payloads)
│       └── get-user.req.yaml
├── flows/
│   └── signup-and-order.flow.yaml
├── load/
│   ├── smoke.load.yaml
│   └── peak-checkout.load.yaml
├── data/
│   └── users.csv
├── protos/                       # optional, for gRPC
├── policy.yaml                   # optional workspace guardrails
└── .torr/                        # git-ignored (torr init writes .gitignore)
    ├── secrets.local             # encrypted local secrets (fallback when no keychain)
    ├── runs/                     # local run artefacts
    ├── baselines/                # local baselines (can be committed or cached in CI)
    └── state.db                  # local history/index (SQLite)
```

File kinds are recognized by suffix: `*.req.yaml`, `*.flow.yaml`, `*.load.yaml`, `*.env.yaml`, `_folder.yaml`, `torr.yaml`, `policy.yaml`.

---

## 3. Workspace manifest: `torr.yaml`

```yaml
# yaml-language-server: $schema=https://torr.dev/schemas/v0.1/workspace.json
torr: "0.1"
kind: workspace
name: orders-service
defaultEnvironment: local

defaults:
  timeout: 30s
  followRedirects: true
  http:
    version: auto          # auto | http1 | http2 | h2c
    tls:
      verify: true
      # caCert: ./certs/internal-ca.pem
  headers:
    User-Agent: "torr/{{ $torr.version }}"

tracing:
  propagate: w3c           # w3c | b3 | none — inject traceparent on every request
  sampleRate: 1.0          # fraction of requests flagged sampled=1
  backend:                 # optional: enables trace drill-down in reports
    type: tempo            # tempo | jaeger | otlp-query
    url: http://localhost:3200

ai:
  mode: local-only         # off | local-only | allowed  (org policy may override)
  provider: ollama-local   # references a provider in user/server config, never an API key

openapi:                   # optional; enables contract assertions + AI generation
  - path: ./openapi.yaml
  # - url: http://localhost:8080/openapi.json   (auto-discover from dev server)
```

---

## 4. Environments, variables and secrets

### 4.1 Environment file

```yaml
# environments/staging.env.yaml
torr: "0.1"
kind: environment
name: staging
protected: false
vars:
  baseUrl: https://orders.staging.acme.internal
  tenant: acme
  adminEmail: qa+admin@acme.com
secrets:                                   # references only
  apiKey: secret://keychain/orders/staging-api-key
  dbPassword: secret://vault/kv/data/orders#password
  clientSecret: secret://env/ORDERS_CLIENT_SECRET
```

Secret URI schemes: `keychain`, `local` (encrypted `.torr/secrets.local`), `env`, `vault`, `aws-sm`, `azure-kv`, `gcp-sm`, `server` (team server vault). Inside templates, use `{{ secrets.apiKey }}`.

### 4.2 Variable scopes and precedence (highest wins)

| # | Scope | Lifetime | Set by |
|---|---|---|---|
| 1 | Step/iteration vars | One iteration of one VU | `extract:`, `set:` in flows, data row columns |
| 2 | Flow `vars:` | One flow execution | Flow file |
| 3 | Run overrides | One run | `--var k=v`, MCP/API params |
| 4 | Environment `vars` / `secrets` | — | Env file |
| 5 | Folder `vars` (`_folder.yaml`) | — | Folder file |
| 6 | Workspace `vars` | — | `torr.yaml` |
| 7 | Globals | User profile | `~/.config/torr/globals.yaml` |

### 4.3 Templates

- Syntax: `{{ expr }}`, where `expr` is a **CEL expression** (§8). The simple case is just a name: `{{ baseUrl }}`.
- Built-in dynamic values (namespace `$`):

| Value | Meaning |
|---|---|
| `$uuid` | Random UUIDv4 |
| `$uuid7` | Time-ordered UUIDv7 |
| `$now` / `$nowMs` | RFC 3339 timestamp / epoch ms |
| `$randomInt(a, b)` | Uniform integer |
| `$randomString(n)` | Alphanumeric string |
| `$fake.email()`, `$fake.name()`, ... | Fake-data generators (seedable via `--seed`) |
| `$vu`, `$iter`, `$scenario`, `$shard` | Load context (VU id, iteration number, ...) |
| `$env.NAME` | Process environment variable (only when policy allows) |

- Templates are **compiled once** into segment lists at plan-compile time. Unknown variables are a **compile error** (with a "did you mean?" suggestion), not an empty string.

---

## 5. Request: `*.req.yaml`

```yaml
# requests/users/create-user.req.yaml
torr: "0.1"
kind: request
name: Create user
description: Creates a user in the current tenant.
tags: [users, smoke]

http:
  method: POST
  url: "{{ baseUrl }}/v1/tenants/{{ tenant }}/users"
  query:
    notify: "false"
  headers:
    Content-Type: application/json
    X-Request-Id: "{{ $uuid }}"
  auth:
    type: bearer                     # inherit | none | basic | bearer | apikey | oauth2 | mtls | sigv4 | digest
    token: "{{ secrets.apiKey }}"
  body:
    json:                            # json | text | form | multipart | file | graphql | binary
      email: "{{ $fake.email() }}"
      name: "{{ $fake.name() }}"
      role: member
  # body: { file: ./create-user.body.json }   # sidecar alternative
  options:
    timeout: 5s
    followRedirects: false

assert:                              # CEL, all must be true
  - res.status == 201
  - res.headers["content-type"].startsWith("application/json")
  - res.body.id != ""
  - res.body.email == req.body.email
  - res.time < duration("500ms")
  - res.body.matchesSchema("#/components/schemas/User")   # validates against workspace OpenAPI

extract:                             # CEL → variable (scope: current flow/iteration)
  userId: res.body.id
  location: res.headers["location"]

examples:                            # saved responses (UI "Save as example"); also used for AI context
  - name: created
    status: 201
    body: { file: ./examples/create-user.201.json }

x-notes: "Owned by team-identity"    # extensions allowed under x-*
```

### 5.1 Auth variants (excerpt)

```yaml
auth: { type: basic, username: "{{ user }}", password: "{{ secrets.pass }}" }
auth: { type: apikey, in: header, name: X-API-Key, value: "{{ secrets.apiKey }}" }
auth:
  type: oauth2
  grant: client_credentials          # client_credentials | authorization_code | device_code | password
  tokenUrl: "{{ idpUrl }}/oauth/token"
  clientId: orders-tests
  clientSecret: "{{ secrets.clientSecret }}"
  scopes: [orders.read, orders.write]
  cache: per-run                     # per-run | per-vu | none (token fetched once and shared across VUs)
auth: { type: mtls, cert: "{{ secrets.clientCert }}", key: "{{ secrets.clientKey }}" }
auth: { type: sigv4, service: execute-api, region: ap-south-1, profile: default }
```

### 5.2 Folder defaults: `_folder.yaml`

```yaml
torr: "0.1"
kind: folder
auth: { type: bearer, token: "{{ secrets.apiKey }}" }   # requests use auth: inherit (default)
headers: { X-Tenant: "{{ tenant }}" }
vars: { apiVersion: v1 }
```

### 5.3 Other protocols (Phase 2–3)

```yaml
kind: request
grpc:
  target: "{{ grpcHost }}:443"
  method: orders.v1.OrderService/CreateOrder
  proto: { files: [protos/orders/v1/orders.proto] }   # or reflection: true
  metadata: { authorization: "Bearer {{ secrets.apiKey }}" }
  message: { sku: "ABC-1", qty: 2 }
assert:
  - res.code == "OK"
  - res.message.orderId != ""
```

```yaml
kind: request
ws:
  url: "wss://{{ host }}/stream"
  send:
    - { json: { type: subscribe, channel: orders } }
  expect:
    - within: 2s
      assert: [ msg.json.type == "subscribed" ]
```

---

## 6. Flow: `*.flow.yaml` (multi-step, data-driven)

```yaml
# flows/signup-and-order.flow.yaml
torr: "0.1"
kind: flow
name: Signup and first order
tags: [e2e, checkout]

data:                                 # optional data-driven iterations
  source: { csv: ../data/users.csv }  # csv | json | ndjson | inline | generator
  mode: each                          # each (functional: one run per row) | cycle | random | unique (load)
vars:
  qty: 2

setup:                                # once per run (functional) / once per load test
  - ref: requests/admin/reset-tenant.req.yaml

steps:
  - id: create
    ref: requests/users/create-user.req.yaml
    with:                             # per-step overrides (deep-merged)
      body.json.email: "{{ row.email }}"
    extract:
      userId: res.body.id

  - id: login
    ref: requests/auth/login.req.yaml
    extract:
      token: res.body.accessToken

  - id: order
    request:                          # inline request (allowed in flows)
      http:
        method: POST
        url: "{{ baseUrl }}/v1/orders"
        headers: { Authorization: "Bearer {{ token }}" }
        body: { json: { userId: "{{ userId }}", sku: "SKU-1", qty: "{{ qty }}" } }
    assert:
      - res.status == 201
    retry: { attempts: 3, backoff: 200ms, when: res.status == 409 }

  - id: poll-status
    ref: requests/orders/get-order.req.yaml
    until:                            # polling loop
      condition: res.body.status == "CONFIRMED"
      every: 500ms
      timeout: 10s

  - if: res.body.total > 100          # conditional step
    ref: requests/orders/apply-discount.req.yaml

  - script: |                         # escape hatch (QuickJS); badge "JS" in UI, slower under load
      torr.vars.set("orderCount", (torr.vars.get("orderCount") || 0) + 1);

teardown:                             # always runs (even on failure)
  - ref: requests/users/delete-user.req.yaml
    with: { http.url: "{{ baseUrl }}/v1/users/{{ userId }}" }
```

**Step types:** `ref`, `request` (inline), `group` (nested steps), `parallel` (concurrent sub-steps), `sleep`, `script`, `set` (assign vars), `if`, `until`, `foreach` (over a list expression).

---

## 7. Load profile: `*.load.yaml`

```yaml
# load/peak-checkout.load.yaml
torr: "0.1"
kind: load
name: Peak checkout
environment: staging                    # policy checked: staging must allow load

scenarios:
  browse:
    run: requests/products/list.req.yaml
    weight: 70                          # share of arrivals (open model) or VUs (closed)
  checkout:
    run: flows/signup-and-order.flow.yaml
    weight: 30
    data: { mode: unique }              # each iteration takes a distinct row; partitioned across shards/workers

executor:
  type: ramping-arrival-rate            # see table below
  timeUnit: 1s
  stages:
    - { duration: 1m, target: 50 }      # iterations per timeUnit
    - { duration: 5m, target: 500 }
    - { duration: 2m, target: 500 }
    - { duration: 1m, target: 0 }
  preAllocatedVUs: 100
  maxVUs: 2000
  gracefulStop: 30s

connections:
  reuse: per-vu                         # per-vu (browser-like) | shared-pool | none (new conn per request)
  maxPerHost: 0                         # 0 = unlimited

thinkTime:                              # closed-model executors only
  distribution: exponential             # constant | uniform | normal | exponential
  mean: 800ms

thresholds:                             # SLO gates, evaluated live and at the end
  - metric: http.duration{scenario:checkout}
    p95: "< 400ms"
    p99: "< 1s"
  - metric: http.errors
    rate: "< 0.5%"
  - metric: checks
    passRate: "> 99%"
  - metric: http.duration
    p99: "< 2s"
    abortOnFail: true                   # stop early if breached ...
    delayAbortEval: 30s                 # ... but not during warm-up

warmup: 30s                             # excluded from summary stats (still shown in charts)

compare:                                # regression check vs baseline (LLD §5.5)
  baseline: main                        # named baseline: server or .torr/baselines/main.json
  metrics: [http.duration.p95, http.duration.p99, http.rps, http.errors.rate]
  minEffect: 5%                         # ignore changes smaller than this
  confidence: 0.95

serverMetrics:                          # optional overlays (HLD §9)
  prometheus:
    url: http://prometheus.staging:9090
    queries:
      cpu: sum(rate(container_cpu_usage_seconds_total{app="orders"}[30s]))
      dbPool: max(hikaricp_connections_active{app="orders"})

limits:                                 # self-imposed caps (policy may impose lower)
  maxRps: 2000
  maxDuration: 15m
```

### 7.1 Executors

| `type` | Model | Key params | Use for |
|---|---|---|---|
| `constant-vus` | closed | `vus`, `duration` | Simple concurrency soak |
| `ramping-vus` | closed | `stages[{duration,target(vus)}]` | Classic ramp up/down |
| `per-vu-iterations` | closed | `vus`, `iterations` | Fixed work per user |
| `shared-iterations` | closed | `vus`, `iterations` | "Run 10k requests total, as fast as possible" |
| `constant-arrival-rate` | **open** | `rate`, `timeUnit`, `duration`, `preAllocatedVUs`, `maxVUs` | **"Can we sustain X RPS?"** (default for the UI's "Load test this") |
| `ramping-arrival-rate` | **open** | `stages[{duration,target(rate)}]` | Capacity search, spike tests |
| `capacity-search` | open (adaptive) | `startRate`, `step`, `stepDuration`, `slo` | Automatically finds the max rate that meets the SLO (binary search on rate) |

Presets in the UI and CLI (`torr load --preset smoke|load|stress|spike|soak|breakpoint`) expand to these executors.

### 7.2 Threshold grammar

```
threshold := metric_selector aggregation comparator value
metric    := http.duration | http.ttfb | http.connect | http.tls | http.dns | http.errors
           | http.rps | checks | iterations | iteration.duration | dropped_iterations | custom.<name>
selector  := metric "{" tag ":" value ("," tag ":" value)* "}"     # tags: scenario, step, request, status, method
aggregation := p50 | p90 | p95 | p99 | p99.9 | max | min | mean | rate | count | passRate
```

---

## 8. Expression language (CEL)

The same language is used in templates, `assert`, `extract`, `if`, `until`, `retry.when` and data generators.

| Binding | Type | Notes |
|---|---|---|
| `req` | map | `method`, `url`, `headers`, `body` (parsed if JSON) |
| `res` | map | `status`, `headers` (case-insensitive), `body` (auto-parsed JSON/XML→map; raw in `res.text`), `time` (duration), `timings{dns,connect,tls,ttfb,download}`, `size` |
| `vars`, `secrets`, `row` | map | Variables, secret values (redacted in output), current data row |
| `env` | map | Environment metadata (`name`, `protected`) |

**Torr extensions** on top of standard CEL: `matchesSchema(ref)`, `jsonpath(expr)`, `regex(pattern)`, `jwt.decode(token)`, `base64.encode/decode`, `sha256()`, `hmac(alg, key, msg)`, `now()`, `duration()`, `timestamp()`, `$fake.*`.

Shorthand `assert` forms that compile to CEL (UI form-builder output):

```yaml
assert:
  - status: 201                 # → res.status == 201
  - header: { content-type: { contains: json } }
  - body: { "$.items": { length: { gt: 0 } } }
  - time: { lt: 500ms }
```

---

## 9. Policy: `policy.yaml` (guardrails)

```yaml
torr: "0.1"
kind: policy
targets:
  allow: ["localhost", "127.0.0.0/8", "::1", "*.staging.acme.internal", "10.20.0.0/16"]
  deny:  ["*.acme.com", "169.254.0.0/16"]
load:
  maxRps: 5000
  maxVUs: 2000
  maxDuration: 30m
environments:
  prod: { load: deny, methods: { DELETE: deny, POST: require-approval } }
callers:                       # caller = ui | cli | ci | mcp | ai | scheduler
  mcp:
    load: { allow: true, maxRps: 200, maxDuration: 2m, targets: loopback-and-private }
    methods: { DELETE: require-approval }
    environments: { staging: require-approval, prod: deny }
  ai:
    execute: require-approval  # AI-proposed requests need a click before they run
```

Precedence: **org (server) ∩ user (`~/.config/torr/policy.yaml`) ∩ workspace ∩ environment**, where the most restrictive value wins. Workspace policy can tighten org policy but never loosen it.

---

## 10. Run result format (stable, agent-friendly)

`torr run --output json` and MCP tool results share this schema (`schemas/v0.1/run-result.json`). It is designed so that **the first ~30 lines answer "did it pass and why not?"**.

```json
{
  "torr": "0.1",
  "kind": "functional-result",
  "runId": "run_01JF3W8Y4M2X",
  "verdict": "failed",
  "summary": { "total": 12, "passed": 10, "failed": 2, "skipped": 0, "durationMs": 1840 },
  "failures": [
    {
      "path": "flows/signup-and-order.flow.yaml#order",
      "assertion": "res.status == 201",
      "actual": { "status": 500 },
      "response": { "status": 500, "bodyPreview": "{\"error\":\"duplicate sku\"}", "truncated": false },
      "location": { "file": "flows/signup-and-order.flow.yaml", "line": 31, "column": 9 }
    }
  ],
  "artifacts": { "junit": ".torr/runs/run_01JF3W8Y4M2X/junit.xml", "html": ".torr/runs/run_01JF3W8Y4M2X/report.html" },
  "provenance": { "gitCommit": "a1b2c3d", "specHash": "sha256:…", "environment": "local", "torrVersion": "0.1.0" }
}
```

```json
{
  "torr": "0.1",
  "kind": "load-result",
  "runId": "run_01JF3X2…",
  "verdict": "passed",
  "trust": { "level": "amber", "reasons": ["generator and target on same host", "schedule lag p99 = 3.2ms"] },
  "summary": {
    "durationS": 540, "requests": 241873, "rps": 447.9, "errorRate": 0.0012, "droppedIterations": 0,
    "latencyMs": { "p50": 41.2, "p90": 88.0, "p95": 121.4, "p99": 310.9, "p999": 702.0, "max": 1290.4 },
    "serviceTimeMs": { "p99": 296.3 }
  },
  "thresholds": [ { "expr": "http.duration{scenario:checkout} p95 < 400ms", "actual": 188.2, "passed": true } ],
  "comparison": {
    "baseline": "main@9f8e7d6",
    "changes": [ { "metric": "http.duration.p95", "baseline": 110.3, "current": 121.4, "deltaPct": 10.1, "ci95": [6.2, 13.9], "significant": true } ]
  },
  "byRequest": [ { "name": "Create order", "count": 72561, "p95": 188.2, "errors": { "500": 41 } } ],
  "artifacts": { "hlog": "….hlog", "intervals": "….ndjson.zst", "html": "…/report.html" }
}
```

Exit codes: see LLD §12.3.

---

## 11. Versioning and compatibility

- `torr: "MAJOR.MINOR"`. Minor versions are additive. Major versions come with `torr migrate` (automatic, idempotent, writes a backup).
- Pre-1.0: breaking changes allowed per minor, always with a migrator.
- Readers accept the current and previous major. Writers always emit the current version.
- Extension namespace `x-*` is preserved verbatim on round-trips.

## 12. Interoperability mapping (Phase 0 deliverable)

| Source | Import | Export | Notes |
|---|---|---|---|
| OpenCollection (Bruno YAML) | ✅ lossless target | ✅ | Map request/folder/env 1:1; Torr `flow`/`load`/`policy` kept as `x-torr` |
| Postman v2.1 | ✅ | ◐ | Scripts → auto-convert common `pm.*` patterns to `assert`/`extract`; the rest → `script` steps (QuickJS `pm` shim) |
| OpenAPI 3.0/3.1 | ✅ | — | One request per operation, examples → bodies, schemas → `matchesSchema` |
| cURL | ✅ | ✅ | Paste anywhere in the UI |
| HAR | ✅ | — | Also the input for traffic-shaped load models (Phase 4) |
| k6 | — | ◐ | Export a load profile to a k6 script for teams standardised on k6 |
| JUnit XML | — | ✅ (results) | |
