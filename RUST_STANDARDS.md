# Rust Code Standards & Conventions

Code standards for the claude-monitor project. Covers error handling, async patterns, testing, module organization, and extensibility.

## 1. Error Handling

### MonitorError Enum

All fallible functions across library crates return `Result<T>` from `monitor_core::error`. The central error type is `MonitorError`, defined with `thiserror`:

```rust
// monitor-core/src/error.rs

#[derive(Error, Debug)]
pub enum MonitorError {
    #[error("Failed to read file {path}: {source}")]
    FileRead { path: PathBuf, #[source] source: std::io::Error },

    #[error("Failed to parse JSON: {0}")]
    JsonParse(#[from] serde_json::Error),

    #[error("Invalid timestamp format: {0}")]
    TimestampParse(String),

    #[error("Unknown model: {0}")]
    UnknownModel(String),

    #[error("Invalid plan type: {0}")]
    InvalidPlan(String),

    #[error("Data path not found: {0}")]
    DataPathNotFound(PathBuf),

    #[error("No JSONL files found in {0}")]
    NoDataFiles(PathBuf),

    #[error("Analysis panicked: {0}")]
    AnalysisPanic(String),

    #[error("Terminal error: {0}")]
    Terminal(String),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, MonitorError>;
```

### Thiserror Patterns

| Pattern | Usage |
|---------|-------|
| `#[from]` | Auto-generates `From<T>` impl, enabling `?` operator. Used for `serde_json::Error`, `std::io::Error`, `anyhow::Error`. |
| `#[source]` | Marks the inner error for `Error::source()` chaining without auto-`From`. Used when extra context (e.g. a file path) must be attached. |
| `#[error(transparent)]` | Delegates `Display` and `source()` to the inner error. Used for pass-through wrappers like `Io` and `Other`. |
| Manual construction | Variants like `InvalidPlan(String)` require explicit `Err(MonitorError::InvalidPlan(...))`. |

### The Anyhow Boundary Rule

`anyhow::Result` is used **only** in the binary crate (`claude-monitor`):

- `main.rs` — returns `anyhow::Result<()>`
- `bootstrap.rs` — directory setup and logging initialization

All library crates (`monitor-core`, `monitor-data`, `monitor-runtime`, `monitor-ui`) use `monitor_core::error::Result<T>` exclusively.

### Graceful Degradation Patterns

**Log-and-skip** — In the reader layer, file/line/JSON parse errors are logged and skipped. Functions return partial results rather than propagating errors:

```rust
// monitor-data/src/reader.rs — load_all_raw_entries()
match std::fs::File::open(file_path) {
    Ok(file) => { /* process lines */ },
    Err(e) => {
        warn!("Error loading raw entries from {}: {}", file_path.display(), e);
    }
}
```

**Retry with fallback to stale cache** — The data manager retries up to 3 times with exponential backoff. On complete failure, it returns the last cached result:

```rust
// monitor-runtime/src/data_manager.rs
Err(e) => {
    tracing::warn!(error = %e, "fetch failed; falling back to cached data");
    self.last_error = Some(e);
    self.cache.clone()
}
```

**Panic-to-error conversion** — The analysis pipeline catches panics and converts them to `MonitorError::AnalysisPanic`:

```rust
// monitor-runtime/src/data_manager.rs — DefaultFetcher
std::panic::catch_unwind(AssertUnwindSafe(move || {
    analyze_usage(Some(hours_back), false, data_path.as_deref(), true)
}))
.map_err(|e| {
    let msg = e.downcast_ref::<&str>().map(|s| (*s).to_string())
        .or_else(|| e.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string());
    MonitorError::AnalysisPanic(msg)
})
```

---

## 2. Async Patterns

### Tokio Runtime

The binary uses `#[tokio::main]` as the async entrypoint:

```rust
// claude-monitor/src/main.rs
#[tokio::main]
async fn main() -> Result<()> { ... }
```

### mpsc Channel Communication

Cross-task communication uses `tokio::sync::mpsc` channels — **never** shared mutable state.

**Creating channels:**
```rust
// monitor-runtime/src/orchestrator.rs
let (tx, rx) = mpsc::channel(16);
```

**Sending (async, in background task):**
```rust
if let Err(e) = tx.send(snapshot).await {
    tracing::warn!(error = %e, "failed to send monitoring snapshot; receiver dropped");
}
```

**Receiving (non-blocking, in TUI event loop):**
```rust
// monitor-ui/src/app.rs — drain all pending updates without blocking
loop {
    match rx.try_recv() {
        Ok(data) => self.update_from_monitoring(data),
        Err(mpsc::error::TryRecvError::Empty) => break,
        Err(mpsc::error::TryRecvError::Disconnected) => {
            self.should_quit = true;
            break;
        }
    }
}
```

### Background Task Spawning

`tokio::spawn` launches long-lived background tasks. The handle is wrapped in a domain type with `abort()`:

```rust
// monitor-runtime/src/orchestrator.rs
let handle = tokio::spawn(async move {
    self.monitoring_loop(tx).await;
});

pub struct MonitoringHandle {
    handle: tokio::task::JoinHandle<()>,
}

impl MonitoringHandle {
    pub fn abort(&self) { self.handle.abort(); }
}
```

### block_in_place for Blocking I/O

The data pipeline performs blocking file I/O. Use `block_in_place` to avoid starving the Tokio executor:

```rust
// monitor-runtime/src/orchestrator.rs
let analysis = tokio::task::block_in_place(|| data_manager.get_data(force));
```

### select! for Multiplexing

`tokio::select!` races independent futures. Used to handle TUI exit and Ctrl+C signals:

```rust
// claude-monitor/src/main.rs
tokio::select! {
    result = app.run_realtime(rx) => {
        handle.abort();
        result?;
    }
    _ = tokio::signal::ctrl_c() => {
        handle.abort();
    }
}
```

### Periodic Tasks with interval

```rust
// monitor-runtime/src/orchestrator.rs
let mut interval = time::interval(self.update_interval);
interval.tick().await; // consume first immediate tick

loop {
    interval.tick().await;
    if tx.is_closed() { break; }
    self.fetch_and_send(&mut data_manager, &mut session_monitor, &tx, false).await;
}
```

### Arc for Cheap Data Sharing

`Arc<AnalysisResult>` avoids cloning large results when sending over channels:

```rust
// monitor-runtime/src/orchestrator.rs
pub analysis: Arc<AnalysisResult>,

let arc = Arc::new(result);
self.cache = Some(Arc::clone(&arc));
```

---

## 3. Testing Patterns

### Inline Test Modules

All unit tests live in inline `#[cfg(test)]` modules in the same file as their subject code:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_something() { ... }
}
```

### Async Tests

Use `#[tokio::test]` with multi-thread flavor when testing spawned tasks:

```rust
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_start_and_abort() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().to_str().unwrap().to_string();

    let orch = MonitoringOrchestrator::new(60, Some(path), "pro".to_string());
    let (_rx, handle) = orch.start();

    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.abort();
}
```

### tempfile::TempDir for Filesystem Tests

Create isolated temporary directories that auto-clean on drop:

```rust
let dir = tempfile::TempDir::new().unwrap();
let path = dir.path().to_str().unwrap().to_string();
// pass `path` to code under test
// `dir` is cleaned up when dropped
```

When the directory must outlive the setup phase, return it alongside the subject:

```rust
fn make_manager_with_dir(ttl_secs: u64) -> (DataManager, tempfile::TempDir) {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = dir.path().to_str().unwrap().to_string();
    let mgr = DataManager::new(ttl_secs, 24, Some(path));
    (mgr, dir) // caller holds dir to keep it alive
}
```

### Test Data Builders (make_entry)

Each crate defines local `make_entry()` helpers with sensible defaults:

```rust
// monitor-data/src/aggregator.rs
fn make_entry(ts_str: &str, input: u64, output: u64, cost: f64, model: &str) -> UsageEntry {
    UsageEntry {
        timestamp: DateTime::parse_from_rfc3339(ts_str).unwrap().with_timezone(&Utc),
        input_tokens: input,
        output_tokens: output,
        cache_creation_tokens: 0,
        cache_read_tokens: 0,
        cost_usd: cost,
        model: model.to_string(),
        message_id: ts_str.to_string(),
        request_id: ts_str.to_string(),
    }
}
```

For complex structures, build layer by layer:

```rust
let mut analysis = make_empty_analysis();
analysis.blocks = vec![block];
analysis.total_tokens = 1_000;
```

### Filesystem Test Helpers

Write fixture JSONL files programmatically:

```rust
// monitor-data/src/reader.rs
fn write_jsonl(dir: &Path, name: &str, lines: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let mut file = std::fs::File::create(&path).unwrap();
    for line in lines { writeln!(file, "{}", line).unwrap(); }
    path
}

fn sample_entry(ts: &str, input: u64, output: u64, msg_id: &str, req_id: &str) -> String {
    serde_json::json!({
        "timestamp": ts, "input_tokens": input, "output_tokens": output,
        "model": "claude-3-5-sonnet-20241022", "message_id": msg_id, "requestId": req_id,
    }).to_string()
}
```

### Mock Traits for Deterministic Testing

The `AnalysisFetcher` trait enables mock injection:

```rust
// monitor-runtime/src/data_manager.rs
struct FailThenSucceedFetcher {
    fail_count: u32,
    call_count: Arc<AtomicU32>,
}

impl AnalysisFetcher for FailThenSucceedFetcher {
    fn fetch(&self, _hours_back: u64, _data_path: Option<&str>) -> Result<AnalysisResult, MonitorError> {
        let n = self.call_count.fetch_add(1, Ordering::SeqCst);
        if n < self.fail_count {
            Err(MonitorError::AnalysisPanic(format!("mock failure #{}", n + 1)))
        } else {
            Ok(empty_result())
        }
    }
}
```

### Integration Tests

Full-pipeline tests live in separate `tests/` directories and use shared fixture files:

```rust
// monitor-data/tests/pipeline_integration.rs
fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .canonicalize()
        .expect("fixtures directory must exist")
}
```

### Assertion Conventions

| Pattern | Example |
|---------|---------|
| Equality | `assert_eq!(periods.len(), 2);` |
| Float comparison | `assert!((value - expected).abs() < 1e-9);` |
| String content | `assert!(msg.contains("Failed to read file"));` |
| Range check | `assert!(tpm > 10.0 && tpm < 13.0, "burn rate should be ~11, got {tpm}");` |

---

## 4. Module Organization

### Workspace Layout

Five crates with strictly downward dependency flow:

```
claude-monitor          CLI entrypoint, bootstrap, anyhow boundary
  -> monitor-runtime    async orchestration, background refresh, mpsc channels
       -> monitor-data  JSONL discovery, parsing, session analysis, aggregation
            -> monitor-core  domain models, pricing, plans, settings, errors
       -> monitor-ui    ratatui TUI rendering, views, themes, components
            -> monitor-core
            -> monitor-runtime
```

### Crate Responsibilities

| Crate | Responsibility | Must NOT contain |
|-------|---------------|-----------------|
| `monitor-core` | Domain-wide models, error types, pricing, plans, settings, calculations | Module-specific logic, file I/O, UI code, async runtime code |
| `monitor-data` | JSONL file discovery (walkdir), entry parsing, session blocking, aggregation | UI rendering, async orchestration, CLI argument parsing |
| `monitor-runtime` | Async task orchestration, mpsc channels, data caching, session monitoring | Direct file parsing, UI rendering, CLI entrypoint logic |
| `monitor-ui` | ratatui TUI rendering, views, themes, reusable widgets | Data loading, file discovery, background task management |
| `claude-monitor` | CLI entrypoint, bootstrap, route to views | Library logic—this is the only crate that may use `anyhow` |

### Module Exports per Crate

**monitor-core** (`lib.rs`):
```
calculations, data_processors, error, formatting, models,
notifications, p90, plans, pricing, settings, time_utils
```

**monitor-data** (`lib.rs`):
```
aggregator, analysis, analyzer, reader
```

**monitor-runtime** (`lib.rs`):
```
data_manager, orchestrator, session_monitor
```

**monitor-ui** (`lib.rs`):
```
app, components (header, indicators, progress_bar), session_view, table_view, themes
```

### Key Boundary Rules

1. **Dependencies flow downward only.** No crate may depend on a crate above it in the hierarchy.
2. **monitor-core is pure domain logic.** It holds models, calculations, and error types. It never imports from other workspace crates.
3. **monitor-data owns the data pipeline.** File discovery, JSONL parsing, session blocking, and aggregation all live here.
4. **monitor-runtime owns async orchestration.** All `tokio::spawn`, mpsc channel management, and background refresh logic goes here.
5. **monitor-ui owns rendering.** All ratatui, crossterm, and terminal state management lives here. Views in `session_view.rs` and `table_view.rs`, reusable widgets in `components/`.
6. **claude-monitor is the thin binary.** It loads settings, calls bootstrap, and delegates to runtime + UI. It's the only crate allowed to use `anyhow`.

---

## 5. Extensibility Patterns

### Adding a New Model's Pricing

1. Define a pricing function in `monitor-core/src/pricing.rs`:

```rust
fn my_model_pricing() -> ModelPricing {
    ModelPricing::new(
        0.25,   // $/M input tokens
        1.25,   // $/M output tokens
        0.30,   // $/M cache-creation tokens
        0.03,   // $/M cache-read tokens
    )
}
```

2. Register it in `default_pricing_map()`:

```rust
map.insert("claude-4-haiku".to_string(), my_model_pricing());
```

3. Optionally add a keyword fallback in `get_pricing_for_model()` if the model name follows a new naming pattern.

**Resolution order:** normalized name -> original name -> keyword fallback (`"opus"`, `"sonnet"`, `"haiku"`) -> sonnet pricing as ultimate default.

**Runtime override:** Callers can pass custom pricing via `PricingCalculator::new(Some(map))` which merges overrides on top of defaults.

### Adding a New Plan Type

1. Add a variant to `PlanType` in `monitor-core/src/plans.rs`:

```rust
pub enum PlanType {
    Pro,
    Max5,
    Max20,
    Custom,
    Enterprise, // new
}
```

2. Update `FromStr`:

```rust
"enterprise" => Ok(PlanType::Enterprise),
```

3. Add config to `plan_configs()`:

```rust
map.insert(PlanType::Enterprise, PlanConfig {
    name: "enterprise".to_string(),
    token_limit: 100_000,
    cost_limit: 100.0,
    message_limit: 1000,
    display_name: "Enterprise".to_string(),
});
```

4. Update CLI argument `value_parser` in `Settings` and add tests.

### Adding a New Model Normalization

Update `normalize_model_name()` in `monitor-core/src/models.rs`:

- Add fast-path detection for new naming patterns (e.g., `claude-5-*`)
- Add keyword mapping for new model families
- Unknown models pass through unchanged

### Adding a New Notification Type

1. Define a key constant in `monitor-core/src/notifications.rs`:

```rust
pub const KEY_MY_ALERT: &str = "my_alert";
```

2. Use via `NotificationManager`:

```rust
let mut mgr = NotificationManager::with_default_path()?;
if mgr.should_notify(KEY_MY_ALERT, 24.0) { // 24-hour cooldown
    // fire notification
    mgr.mark_notified(KEY_MY_ALERT);
}
```

State is persisted to `~/.claude-monitor/notification_states.json` with timestamp-based cooldown suppression.

### Using the BlockLike Trait for Custom Calculations

Implement `BlockLike` from `monitor-core/src/calculations.rs` on any block-like type:

```rust
pub trait BlockLike {
    fn is_active(&self) -> bool;
    fn duration_minutes(&self) -> f64;
    fn total_tokens(&self) -> u64;
    fn cost_usd(&self) -> f64;
    fn end_time(&self) -> DateTime<Utc>;
}
```

Then use `BurnRateCalculator` methods generically:

```rust
let rate = BurnRateCalculator::calculate_burn_rate(&my_block);
let projection = BurnRateCalculator::project_block_usage(rate, end, tokens, cost);
let hourly = BurnRateCalculator::calculate_hourly_burn_rate(&blocks, now);
```

### Injecting Custom Data Sources

Implement `AnalysisFetcher` from `monitor-runtime/src/data_manager.rs`:

```rust
pub trait AnalysisFetcher {
    fn fetch(&self, hours_back: u64, data_path: Option<&str>) -> Result<AnalysisResult, MonitorError>;
}
```

Inject via `DataManager::with_fetcher(ttl, hours, path, my_fetcher)`. This is also how mock fetchers work in tests.

### Adding a New Theme

Define a constructor in `monitor-ui/src/themes.rs` that fills all fields of the `Theme` struct (50+ style fields covering header, text, status, progress, cost thresholds, model colors, table, notifications, and velocity indicators).

Register the new theme name in the theme selection logic in `app.rs` and in the `Settings` `value_parser` list.
