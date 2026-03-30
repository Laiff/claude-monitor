# Architecture Documentation

Real-time TUI for monitoring Claude Code token usage, costs, and session limits.
Built as a Rust 1.75+ Cargo workspace with five crates, async tokio runtime, and ratatui terminal UI.

---

## Table of Contents

1. [Crate Dependency Diagram](#1-crate-dependency-diagram)
2. [Data Flow Documentation](#2-data-flow-documentation)
3. [Architecture Decision Records](#3-architecture-decision-records)
4. [Public API Surface per Crate](#4-public-api-surface-per-crate)
5. [Component Interaction](#5-component-interaction)

---

## 1. Crate Dependency Diagram

### Workspace Layout

```
claude-monitor/
├── Cargo.toml                  # Workspace root (resolver v2, edition 2021)
├── crates/
│   ├── claude-monitor/         # Binary entrypoint
│   ├── monitor-core/           # Domain models, pricing, plans, errors
│   ├── monitor-data/           # JSONL discovery, parsing, aggregation
│   ├── monitor-ui/             # ratatui TUI: views, themes, components
│   └── monitor-runtime/        # Async orchestration, background refresh
└── docs/
    └── ARCHITECTURE.md
```

### Dependency Graph

Dependencies flow strictly downward. No circular dependencies exist.

```
┌──────────────────────────────────────────────────────────────┐
│                      claude-monitor                          │
│                    (binary entrypoint)                       │
│           CLI parsing, bootstrap, view dispatch              │
└────────┬──────────────┬──────────────┬───────────────────────┘
         │              │              │
         ▼              │              ▼
┌─────────────────┐     │     ┌─────────────────┐
│  monitor-runtime│     │     │   monitor-ui    │
│  (async orch.)  │     │     │  (ratatui TUI)  │
│  orchestrator   │     │     │  app, views,    │
│  data_manager   │     │     │  themes,        │
│  session_monitor│     │     │  components     │
└────┬────────┬───┘     │     └────────┬────────┘
     │        │         │              │
     │        ▼         │              │
     │  ┌────────────┐  │              │
     │  │monitor-data│  │              │
     │  │ (pipeline) │  │              │
     │  │ reader     │  │              │
     │  │ analyzer   │  │              │
     │  │ aggregator │  │              │
     │  │ analysis   │  │              │
     │  └─────┬──────┘  │              │
     │        │         │              │
     ▼        ▼         ▼              ▼
┌──────────────────────────────────────────────────────────────┐
│                       monitor-core                           │
│                   (domain foundation)                        │
│  models, error, plans, pricing, settings, calculations,      │
│  formatting, notifications, time_utils, data_processors, p90 │
└──────────────────────────────────────────────────────────────┘
```

### Inter-Crate Dependencies (Cargo.toml)

| Crate | Depends On |
|-------|-----------|
| `claude-monitor` | `monitor-core`, `monitor-data`, `monitor-ui`, `monitor-runtime` |
| `monitor-runtime` | `monitor-core`, `monitor-data` |
| `monitor-ui` | `monitor-core`, `monitor-runtime` |
| `monitor-data` | `monitor-core` |
| `monitor-core` | *(no workspace deps — leaf crate)* |

### Key External Dependencies

| Dependency | Used By | Purpose |
|-----------|---------|---------|
| `tokio` | runtime, binary | Async executor, mpsc channels, timers |
| `ratatui` + `crossterm` | ui | Terminal rendering and input |
| `serde` + `serde_json` | all | JSON serialization/deserialization |
| `chrono` + `chrono-tz` | core, data, runtime | Timestamp handling and timezones |
| `clap` | core | CLI argument parsing |
| `thiserror` | core | Ergonomic error derivation |
| `anyhow` | binary | Top-level error reporting |
| `walkdir` | data | Recursive directory traversal |
| `tracing` | all | Structured logging |
| `dirs` | data, core | Home directory resolution |

---

## 2. Data Flow Documentation

### 2.1 Realtime View Pipeline

The realtime view uses a producer-consumer architecture with tokio mpsc channels.

```
┌─────────────────────────────────────────────────────────────────────┐
│  main.rs                                                            │
│                                                                     │
│  1. Settings::load_with_last_used()                                 │
│  2. bootstrap::ensure_directories()                                 │
│  3. bootstrap::setup_logging()                                      │
│  4. bootstrap::discover_data_path()                                 │
│     └─ Probes ~/.claude/projects/ then ~/.config/claude/projects/   │
│                                                                     │
│  5. MonitoringOrchestrator::new(refresh_rate, data_path, plan)      │
│  6. orchestrator.start()                                            │
│     └─ Returns (mpsc::Receiver<MonitoringData>, MonitoringHandle)   │
│                                                                     │
│  7. tokio::select! {                                                │
│         app.run_realtime(rx)    // TUI event loop                   │
│         tokio::signal::ctrl_c() // graceful shutdown                │
│     }                                                               │
└─────────────────────────────────────────────────────────────────────┘

         ┌───── mpsc channel ─────┐
         │                        │
         ▼                        │
┌─────────────────┐      ┌────────┴─────────────────────────────────┐
│   App (TUI)     │      │   MonitoringOrchestrator (tokio task)    │
│                 │      │                                          │
│ loop {          │      │ monitoring_loop():                       │
│   render(frame) │      │   DataManager + SessionMonitor created   │
│   poll(250ms)   │      │                                          │
│   try_recv(rx)  │◄─────│   loop {                                 │
│   update state  │      │     interval.tick().await                │
│ }               │      │     block_in_place {                     │
│                 │      │       data_manager.get_data()            │
└─────────────────┘      │     }                                    │
                         │     session_monitor.update()             │
                         │     tx.send(MonitoringData)              │
                         │   }                                      │
                         └──────────────────────────────────────────┘

                         ┌──────────────────────────────────────────┐
                         │   DataManager                            │
                         │                                          │
                         │   get_data(force) {                      │
                         │     if cache valid → return Arc<cache>   │
                         │     else fetch_with_retry() {            │
                         │       up to 3 attempts                   │
                         │       exponential backoff (0/100/200ms)  │
                         │       fallback to stale cache            │
                         │     }                                    │
                         │   }                                      │
                         │                                          │
                         │   fetch calls: analyze_usage()           │
                         │   wrapped in catch_unwind for safety     │
                         └──────────────────────────────────────────┘
```

**MonitoringData** — the snapshot sent over the channel:

| Field | Type | Source |
|-------|------|--------|
| `analysis` | `Arc<AnalysisResult>` | DataManager |
| `token_limit` | `u64` | `Plans::get_token_limit(&plan)` |
| `plan` | `String` | CLI setting |
| `session_id` | `Option<String>` | SessionMonitor |
| `session_count` | `usize` | SessionMonitor |

### 2.2 Table View Pipeline

Table views (daily/monthly) are synchronous — no background tasks.

```
main.rs
  │
  ├─ analyze_usage(hours_back, data_path)
  │   └─ Returns AnalysisResult with Vec<SessionBlock>
  │
  ├─ UsageAggregator::aggregate_from_blocks(blocks, "daily"|"monthly")
  │   └─ Returns Vec<AggregatedPeriod>
  │
  ├─ UsageAggregator::calculate_totals(periods)
  │   └─ Returns AggregatedStats (cross-period sums)
  │
  ├─ Map AggregatedPeriod → Vec<TableRowData>
  │   Map AggregatedStats → TableTotals
  │
  └─ App::run_table(rows, totals)
      └─ Static render loop with keyboard polling
```

### 2.3 Data Reading Pipeline

Core data transformation from filesystem to domain objects:

```
Step 1: File Discovery
┌──────────────────────────────────────────────┐
│  reader::find_jsonl_files(data_path)         │
│  • walkdir walks ~/.claude/projects/         │
│  • Collects all *.jsonl files                │
│  • Sorts by path for deterministic ordering  │
│  → Vec<PathBuf>                              │
└──────────────────────┬───────────────────────┘
                       ▼
Step 2: Parse & Deduplicate
┌──────────────────────────────────────────────┐
│  reader::load_usage_entries(data_path, ...)  │
│  • For each JSONL file:                      │
│    - Parse each line as serde_json::Value    │
│    - Extract timestamp, tokens, cost, model  │
│    - Deduplicate by "{msg_id}:{req_id}"      │
│    - Filter by hours_back cutoff             │
│    - Calculate cost via PricingCalculator    │
│  • Sort all entries by timestamp             │
│  → (Vec<UsageEntry>, Option<Vec<Value>>)     │
└──────────────────────┬───────────────────────┘
                       ▼
Step 3: Session Blocking
┌──────────────────────────────────────────────┐
│  analyzer::SessionAnalyzer::transform_to_    │
│  blocks(entries)                             │
│  • Group entries into 5-hour windows         │
│  • Anchor on first entry's hour boundary     │
│  • New block when:                           │
│    - Entry timestamp >= block end_time, OR   │
│    - Gap since last entry >= 5 hours         │
│  • Insert gap blocks for inactivity periods  │
│  • Accumulate per-model stats per block      │
│  • Mark blocks with end_time > now as active │
│  → Vec<SessionBlock>                         │
└──────────────────────┬───────────────────────┘
                       ▼
Step 4: Burn Rate & Projections
┌──────────────────────────────────────────────┐
│  BurnRateCalculator::calculate_burn_rate()   │
│  • For active blocks only                    │
│  • tokens_per_minute = tokens / minutes      │
│  • cost_per_hour = cost / minutes * 60       │
│                                              │
│  BurnRateCalculator::project_block_usage()   │
│  • Extrapolate to block end time             │
│  • Estimate remaining minutes before limit   │
│  → Updated SessionBlock with burn_rate,      │
│    projection_data                           │
└──────────────────────┬───────────────────────┘
                       ▼
Step 5: Limit Detection
┌──────────────────────────────────────────────┐
│  analyzer::SessionAnalyzer::detect_limits()  │
│  • Scan raw JSONL for system/user messages   │
│  • Identify: opus_limit, system_limit,       │
│    general_limit                             │
│  • Parse wait times and reset timestamps     │
│  • Attach limits to matching session blocks  │
│    by timestamp overlap                      │
│  → Vec<LimitDetection> attached to blocks    │
└──────────────────────┬───────────────────────┘
                       ▼
Step 6: Result Assembly
┌──────────────────────────────────────────────┐
│  AnalysisResult {                            │
│    blocks: Vec<SessionBlock>,                │
│    metadata: AnalysisMetadata,               │
│    entries_count, total_tokens, total_cost    │
│  }                                           │
└──────────────────────────────────────────────┘
```

---

## 3. Architecture Decision Records

### ADR-1: Five-Crate Workspace Split

**Decision:** Organize the project as a Cargo workspace with five crates: `claude-monitor` (binary), `monitor-core`, `monitor-data`, `monitor-ui`, `monitor-runtime`.

**Context:** The project spans CLI parsing, domain logic, file I/O, async orchestration, and terminal rendering — each with distinct dependency profiles and change cadences.

**Rationale:**
- **Compile-time isolation:** Changes to TUI rendering don't recompile the data pipeline and vice versa. Incremental builds are faster.
- **Dependency hygiene:** `monitor-core` has no heavy deps (no tokio, no ratatui). Crates only pull in what they need.
- **Enforced architecture:** The Cargo dependency graph enforces the layering — `monitor-core` cannot accidentally import UI code.
- **Testability:** Each crate is independently testable. Domain logic tests don't need a terminal or async runtime.
- **Clear boundaries:** The downward dependency flow (`binary → runtime/ui → data → core`) makes the architecture legible.

**Consequences:** Five `Cargo.toml` files to maintain. Workspace-level dependency management (`[workspace.dependencies]`) mitigates version drift.

---

### ADR-2: Tokio mpsc Channels over Shared Mutable State

**Decision:** Use `tokio::sync::mpsc` channels to communicate between the background monitoring task and the TUI, rather than `Arc<Mutex<T>>` or other shared-state approaches.

**Context:** The monitoring loop runs on a background tokio task, periodically fetching data. The TUI runs a synchronous event loop on the main thread. They need to exchange `MonitoringData` snapshots.

**Rationale:**
- **No lock contention:** mpsc channels are lock-free from the consumer's perspective. The TUI never blocks waiting for data.
- **Backpressure:** If the TUI falls behind, `try_recv()` drains all pending messages. No stale-data accumulation.
- **Clean ownership:** Each `MonitoringData` snapshot is moved across the channel. No shared references, no lifetime complexity.
- **Graceful shutdown:** When the TUI drops the receiver, the monitoring loop detects a closed channel and exits naturally.

**Consequences:** The TUI always renders the latest snapshot it has received, which may be slightly stale (up to `refresh_rate` seconds). This is acceptable for a monitoring dashboard.

---

### ADR-3: TTL-Cached DataManager with Retry

**Decision:** Wrap the `analyze_usage()` pipeline in a `DataManager` that caches results for 30 seconds, retries up to 3 times with exponential backoff, and falls back to stale cache on failure.

**Context:** The data pipeline reads from the filesystem (`.jsonl` files), which involves I/O latency and potential transient failures. The monitoring loop calls it every `refresh_rate` seconds.

**Rationale:**
- **Avoid redundant I/O:** The 30-second TTL cache prevents re-reading files on every tick when `refresh_rate < 30s`.
- **Resilience:** Transient I/O failures (file locks, NFS hiccups) are handled by retry with backoff (0ms → 100ms → 200ms).
- **Graceful degradation:** If all retries fail, the stale cache provides continuity rather than blanking the dashboard.
- **Panic safety:** `analyze_usage()` is wrapped in `catch_unwind` to convert panics into `MonitorError::AnalysisPanic`, preventing task crashes.

**Consequences:** Data may be up to 30 seconds stale during normal operation. The `force_refresh` flag allows bypassing the cache when needed (e.g., initial fetch).

---

### ADR-4: Ratatui for Terminal UI

**Decision:** Use `ratatui` (with `crossterm` backend) for the terminal user interface rather than a web UI, Electron app, or other GUI framework.

**Context:** The tool monitors Claude Code usage during active coding sessions. Users are already in their terminal.

**Rationale:**
- **Zero context switch:** Users run `claude-monitor` in a terminal pane alongside their editor. No browser tab or separate window needed.
- **Low overhead:** No web server, no DOM, no JavaScript runtime. The TUI runs in ~10MB of RAM.
- **Cross-platform:** `crossterm` abstracts platform differences (Windows, macOS, Linux terminal emulators).
- **Rich rendering:** `ratatui` supports styled text, progress bars, tables, and layout constraints — sufficient for a monitoring dashboard.

**Consequences:** No mouse interaction (keyboard-only). Limited to terminal capabilities (256 colors, no images). Acceptable for a developer-focused monitoring tool.

---

### ADR-5: Thiserror Domain Errors with Anyhow at Binary Boundary

**Decision:** Use `thiserror` for the `MonitorError` enum in `monitor-core`. Use `anyhow` only in the binary crate (`claude-monitor`) for top-level error reporting.

**Context:** Error handling needs to be precise in library crates (for pattern matching) but ergonomic at the application boundary (for user-facing messages).

**Rationale:**
- **Typed errors in libraries:** `MonitorError` variants (`FileRead`, `JsonParse`, `UnknownModel`, etc.) enable callers to match on specific errors and handle them differently.
- **`#[from]` conversions:** `thiserror`'s `#[from]` attribute provides automatic conversion from `serde_json::Error`, `std::io::Error`, and `anyhow::Error`.
- **Anyhow at the edge:** The binary crate uses `anyhow::Result` in `main()` for clean error display without exhaustive matching.
- **Single error type:** All workspace crates share one `Result<T>` alias, reducing cognitive overhead.

**Consequences:** New error conditions require adding a variant to `MonitorError`. The `Other(anyhow::Error)` variant serves as an escape hatch for unexpected errors.

---

### ADR-6: 5-Hour Session Blocking Window

**Decision:** Group usage entries into 5-hour rolling-window session blocks, inserting gap blocks when inactivity exceeds 5 hours.

**Context:** Claude Code usage patterns are bursty — intense coding sessions followed by breaks. Raw per-entry data is too granular for meaningful session-level metrics.

**Rationale:**
- **Matches Claude's billing windows:** Token limits and resets align with multi-hour windows.
- **Gap detection:** 5-hour inactivity threshold reliably separates distinct coding sessions.
- **Burn rate stability:** Aggregating over a session block provides stable tokens-per-minute and cost-per-hour metrics, filtering out micro-pauses.

**Consequences:** Sessions shorter than 5 hours show partial block utilization. The `is_active` flag distinguishes ongoing sessions from completed ones.

---

### ADR-7: Settings Persistence with CLI Override

**Decision:** Persist user preferences (theme, timezone, time_format, view, refresh_rate) to `~/.claude-monitor/last_used.json`. CLI flags always override persisted values. Plan is never persisted.

**Context:** Users typically run the tool with the same settings repeatedly but may need to override for specific sessions.

**Rationale:**
- **Convenience:** Users don't need to pass `--theme dark --timezone US/Pacific` every time.
- **Safety:** CLI flags always win, so users can override without editing config files.
- **Plan safety:** Plan is never persisted because switching plans changes token limits and billing — this should always be intentional.

**Consequences:** The `~/.claude-monitor/last_used.json` file must be documented. The `--clear` flag wipes persisted settings for a fresh start.

---

## 4. Public API Surface per Crate

### 4.1 monitor-core

The foundational crate. Exports domain models, error handling, pricing, and utilities. No async dependencies.

#### Models (`models.rs`)

| Type | Kind | Key Fields |
|------|------|-----------|
| `UsageEntry` | struct | `timestamp`, `input_tokens`, `output_tokens`, `cache_creation_tokens`, `cache_read_tokens`, `cost_usd`, `model`, `message_id`, `request_id` |
| `TokenCounts` | struct | `input_tokens`, `output_tokens`, `cache_creation_tokens`, `cache_read_tokens` |
| `SessionBlock` | struct | `id`, `start_time`, `end_time`, `entries`, `token_counts`, `is_active`, `is_gap`, `burn_rate`, `per_model_stats`, `cost_usd`, `limit_messages` |
| `BurnRate` | struct | `tokens_per_minute`, `cost_per_hour` |
| `UsageProjection` | struct | `projected_total_tokens`, `projected_total_cost`, `remaining_minutes` |
| `ModelStats` | struct | `input_tokens`, `output_tokens`, `cache_creation_tokens`, `cache_read_tokens`, `cost_usd`, `entries_count` |
| `LimitMessage` | struct | `limit_type`, `timestamp`, `content`, `reset_time` |
| `CostMode` | enum | `Auto`, `Cached`, `Calculated` |

**Key function:** `normalize_model_name(model: &str) -> String`

#### Error (`error.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `MonitorError` | enum (thiserror) | Domain error with 11 variants |
| `Result<T>` | type alias | `std::result::Result<T, MonitorError>` |

**Variants:** `FileRead`, `JsonParse`, `TimestampParse`, `UnknownModel`, `InvalidPlan`, `DataPathNotFound`, `NoDataFiles`, `AnalysisPanic`, `Terminal`, `Config`, `Io`, `Other`

#### Plans (`plans.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `PlanType` | enum | `Pro`, `Max5`, `Max20`, `Custom` |
| `PlanConfig` | struct | `name`, `token_limit`, `cost_limit`, `message_limit`, `display_name` |
| `Plans` | struct | Static registry with `all_plans()`, `get_plan()`, `get_token_limit()`, etc. |

#### Pricing (`pricing.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `ModelPricing` | struct | Per-model $/million-token rates: `input`, `output`, `cache_creation`, `cache_read` |
| `PricingCalculator` | struct | Memoized cost calculation with 4-level model name fallback |

**Key methods:** `calculate_cost()`, `calculate_cost_with_tokens()`, `calculate_cost_for_entry()`

#### Settings (`settings.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `Settings` | struct (clap) | CLI arguments: `plan`, `view`, `theme`, `timezone`, `refresh_rate`, etc. |
| `LastUsedParams` | struct | Persisted preferences at `~/.claude-monitor/last_used.json` |

**Key method:** `Settings::load_with_last_used()` — parse CLI, merge with persisted, resolve auto values

#### Calculations (`calculations.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `BlockLike` | trait | Abstraction for burn-rate-compatible types: `is_active()`, `duration_minutes()`, `total_tokens()`, `cost_usd()`, `end_time()` |
| `BurnRateCalculator` | struct | Static methods: `calculate_burn_rate()`, `project_block_usage()`, `calculate_hourly_burn_rate()` |

#### Data Processors (`data_processors.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `TimestampProcessor` | struct | `parse(Value) -> Option<DateTime<Utc>>` — handles strings, numbers, null |
| `ExtractedTokens` | struct | Intermediate: `input_tokens`, `output_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens`, `total_tokens` |
| `TokenExtractor` | struct | `extract(Value) -> ExtractedTokens` — handles multiple key naming conventions |
| `DataConverter` | struct | `flatten_nested()`, `extract_model_name()` |

#### Formatting (`formatting.rs`)

| Function | Signature | Purpose |
|----------|-----------|---------|
| `format_number` | `(f64, u32) -> String` | Thousands separators |
| `format_currency` | `(f64) -> String` | USD formatting (`$1,234.56`) |
| `format_time` | `(f64) -> String` | Minutes to `"3h 45m"` |
| `percentage` | `(f64, f64, u32) -> f64` | Safe percentage calculation |

#### Other Modules

| Module | Key Types | Purpose |
|--------|-----------|---------|
| `notifications` | `NotificationManager`, `NotificationState` | Cooldown-based notification state |
| `p90` | `P90Calculator`, `P90Config` | P90 percentile for token limit detection |
| `time_utils` | `TimezoneHandler` | Timezone resolution, display formatting, 12h/24h detection |

---

### 4.2 monitor-data

Data pipeline: file discovery, parsing, session analysis, and aggregation.

#### Reader (`reader.rs`)

| Function | Signature | Purpose |
|----------|-----------|---------|
| `find_jsonl_files` | `(&Path) -> Vec<PathBuf>` | Recursive `.jsonl` discovery via walkdir |
| `load_usage_entries` | `(Option<&str>, Option<u64>, CostMode, bool) -> (Vec<UsageEntry>, Option<Vec<Value>>)` | Parse, deduplicate, filter, and sort entries |
| `load_all_raw_entries` | `(Option<&str>) -> Vec<Value>` | Load all raw JSON without filtering |

#### Analyzer (`analyzer.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `SessionAnalyzer` | struct | Configurable session duration (default 5h) |
| `LimitDetection` | struct | `limit_type`, `timestamp`, `content`, `reset_time` |

**Key methods:** `transform_to_blocks(&[UsageEntry]) -> Vec<SessionBlock>`, `detect_limits(&[Value]) -> Vec<LimitDetection>`

#### Aggregator (`aggregator.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `AggregatedStats` | struct | Token totals + cost + entry count for a period |
| `AggregatedPeriod` | struct | `period_key` (date string), `stats`, `models_used`, `model_breakdowns` |
| `UsageAggregator` | struct | Static methods for daily/monthly aggregation |

**Key methods:** `aggregate_daily()`, `aggregate_monthly()`, `aggregate_from_blocks()`, `calculate_totals()`

#### Analysis (`analysis.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `AnalysisResult` | struct | `blocks`, `metadata`, `entries_count`, `total_tokens`, `total_cost` |
| `AnalysisMetadata` | struct | Timing and counts: `generated_at`, `entries_processed`, `blocks_created`, `limits_detected`, load/transform times |

**Key function:** `analyze_usage(hours_back, quick_start, data_path, include_raw) -> AnalysisResult`

---

### 4.3 monitor-runtime

Async orchestration layer. Bridges data pipeline and TUI via channels.

#### Orchestrator (`orchestrator.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `MonitoringData` | struct | Channel payload: `analysis: Arc<AnalysisResult>`, `token_limit`, `plan`, `session_id`, `session_count` |
| `MonitoringOrchestrator` | struct | `update_interval`, `data_path`, `plan` |
| `MonitoringHandle` | struct | Wraps `JoinHandle<()>` with `abort()` method |

**Key method:** `start(self) -> (mpsc::Receiver<MonitoringData>, MonitoringHandle)`

#### Data Manager (`data_manager.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `AnalysisFetcher` | trait | `fetch(&self, hours_back, data_path) -> Result<AnalysisResult>` |
| `DefaultFetcher` | struct | Calls `analyze_usage()` with `catch_unwind` |
| `DataManager<F>` | struct | TTL cache (30s), retry (3x), stale fallback |

**Key method:** `get_data(&mut self, force_refresh: bool) -> Option<Arc<AnalysisResult>>`

#### Session Monitor (`session_monitor.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `SessionInfo` | struct | `id`, `started_at`, `ended_at`, `tokens`, `cost` |
| `SessionMonitor` | struct | Tracks active session, records session transitions |

**Key method:** `update(&mut self, data: &Value) -> (bool, Vec<String>)`

---

### 4.4 monitor-ui

Terminal UI rendering with ratatui.

#### App (`app.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `ViewMode` | enum | `Realtime`, `Daily`, `Monthly` |
| `App` | struct | Root state: `theme`, `view_mode`, `plan`, `timezone`, `should_quit`, `last_data` |
| `AppData` | struct | Processed snapshot: `total_tokens`, `total_cost`, `token_limit`, `active_block` |
| `ActiveBlockData` | struct | Display values: tokens, cost, elapsed, burn rates, model percentages |

**Key methods:**
- `App::run_realtime(rx: mpsc::Receiver<MonitoringData>) -> io::Result<()>`
- `App::run_table(rows: Vec<TableRowData>, totals: TableTotals) -> io::Result<()>`
- `App::update_from_monitoring(data: MonitoringData)` — converts channel payload to display state

#### Session View (`session_view.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `SessionViewData` | struct | All data needed for the realtime dashboard |

**Key function:** `render_session_view(frame, area, data, theme)` — renders the full dashboard

#### Table View (`table_view.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `TableRowData` | struct | `period`, `models`, token counts, `cost` |
| `TableTotals` | struct | Aggregate totals for footer row |

**Key function:** `render_table_view(frame, area, title, rows, totals, theme)`

#### Themes (`themes.rs`)

| Type | Kind | Purpose |
|------|------|---------|
| `BackgroundType` | enum | `Dark`, `Light`, `Unknown` |
| `Theme` | struct | 35+ style fields for all UI elements |

**Key methods:** `Theme::dark()`, `Theme::light()`, `Theme::classic()`, `Theme::auto_detect()`, `Theme::from_name()`, `Theme::progress_style()`, `Theme::model_style()`, `Theme::velocity_style()`

#### Components (`components/`)

| Component | Purpose |
|-----------|---------|
| `Header` | Dashboard title, separator, plan/timezone info |
| `VelocityIndicator` | Burn rate with emoji tiers (🐌/➡️/🚀/⚡) |
| `CostIndicator` | Current cost vs limit with $/hr rate |
| `TokenProgressBar` | Filled bar with percentage and counts |
| `TimeProgressBar` | Elapsed/remaining time bar |
| `ModelUsageBar` | Multi-colored stacked bar per model |
| `ProgressBarConfig` | Shared bar configuration (width, chars, flags) |

---

## 5. Component Interaction

### 5.1 Startup Sequence

```
User runs: claude-monitor --plan pro --view realtime
                    │
                    ▼
            ┌──────────────┐
            │   main.rs    │
            └──────┬───────┘
                   │
    ┌──────────────┼──────────────────────────────┐
    │              │                              │
    ▼              ▼                              ▼
Settings      bootstrap::           bootstrap::
::load_with_  ensure_directories()  discover_data_path()
last_used()   ~/.claude-monitor/    ~/.claude/projects/
    │         ├── logs/
    │         └── cache/
    │
    ▼
Resolved Settings {
  plan: "pro",
  view: "realtime",
  theme: "dark" (auto-detected),
  timezone: "US/Pacific" (auto-detected),
  refresh_rate: 10,
  ...
}
```

### 5.2 Realtime Mode: Component Interaction

```
┌─────────────────────────────────────────────────────────────────┐
│                         main.rs                                 │
│                                                                 │
│  MonitoringOrchestrator ──start()──► (rx, handle)               │
│                                        │                        │
│  App::new(theme, Realtime, plan, tz)   │                        │
│       │                                │                        │
│       └──run_realtime(rx)──────────────┘                        │
└─────────────────────────────────────────────────────────────────┘

┌──────────────────────────┐          ┌───────────────────────────┐
│    Background Task       │          │      TUI Event Loop       │
│    (tokio spawned)       │          │      (main thread)        │
│                          │          │                           │
│  DataManager             │  mpsc    │  loop {                   │
│    │                     │ channel  │    terminal.draw(|f| {    │
│    └─ get_data()         │─────────►│      render(f)            │
│       │                  │          │    })                     │
│       └─ analyze_usage() │          │    event::poll(250ms)     │
│          │               │          │    rx.try_recv()          │
│          ├─ find_jsonl() │          │    update_from_monitoring │
│          ├─ load entries │          │  }                        │
│          ├─ block(5h)    │          │                           │
│          ├─ burn rates   │          │  Rendering:               │
│          └─ detect limits│          │    SessionViewData        │
│                          │          │    ├─ Header              │
│  SessionMonitor          │          │    ├─ TokenProgressBar    │
│    └─ track session      │          │    ├─ CostIndicator       │
│       transitions        │          │    ├─ TimeProgressBar     │
│                          │          │    ├─ ModelUsageBar       │
│  Sends MonitoringData:   │          │    ├─ VelocityIndicator   │
│    analysis (Arc)        │          │    └─ Predictions         │
│    token_limit           │          │                           │
│    plan                  │          │  Theme applies styles     │
│    session_id            │          │  to all components        │
│    session_count         │          │                           │
└──────────────────────────┘          └───────────────────────────┘
```

### 5.3 Data Transformation Chain

Shows how data transforms as it crosses crate boundaries:

```
Filesystem (.jsonl files)
    │
    │  monitor-data/reader.rs
    ▼
Vec<UsageEntry>                    [monitor-core model]
    │
    │  monitor-data/analyzer.rs
    ▼
Vec<SessionBlock>                  [monitor-core model, with burn_rate from calculations.rs]
    │
    ├──────────────────────────────────────────┐
    │                                          │
    │  monitor-data/analysis.rs                │  monitor-data/aggregator.rs
    ▼                                          ▼
AnalysisResult                           Vec<AggregatedPeriod>
    │                                          │
    │  monitor-runtime/data_manager.rs         │  main.rs (table path)
    ▼                                          ▼
Arc<AnalysisResult>                      Vec<TableRowData> + TableTotals
    │                                          │
    │  monitor-runtime/orchestrator.rs         │  monitor-ui/table_view.rs
    ▼                                          ▼
MonitoringData  ─── mpsc ───►  App        ratatui Table widget
                                │
                                │  monitor-ui/app.rs
                                ▼
                           AppData + ActiveBlockData
                                │
                                │  monitor-ui/session_view.rs
                                ▼
                           SessionViewData
                                │
                                │  monitor-ui/components/*
                                ▼
                           ratatui Paragraph + styled Spans
```

### 5.4 Error Propagation

```
monitor-core           MonitorError (thiserror)
    ▲                      │
    │                      │ #[from] conversions
monitor-data           io::Error, serde_json::Error → MonitorError
    ▲                      │
    │                      │ Result<T, MonitorError>
monitor-runtime        catch_unwind → AnalysisPanic variant
    ▲                 retry + fallback to stale cache
    │                      │
    │                      │ graceful: returns Option<Arc<AnalysisResult>>
claude-monitor         anyhow::Result in main()
                       user-facing error display
```

### 5.5 Shutdown Sequence

```
User presses 'q' or Ctrl+C
         │
         ├─── TUI path: App.should_quit = true
         │    └─ run_realtime() returns
         │       └─ rx (Receiver) dropped
         │          └─ tx.send() fails in monitoring_loop
         │             └─ monitoring_loop exits
         │
         └─── Signal path: tokio::signal::ctrl_c() resolves
              └─ tokio::select! branch wins
                 └─ handle.abort() called
                    └─ monitoring task cancelled

Both paths:
  └─ Terminal restored (raw mode off, alternate screen off, cursor shown)
  └─ LogGuard dropped → tracing flushed
  └─ Process exits
```
