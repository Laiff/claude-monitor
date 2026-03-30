//! TTL-cached data manager for the monitoring runtime.
//!
//! Wraps [`analyze_usage`] with a configurable time-to-live cache and
//! transparent retry logic. Callers use [`DataManager::get_data`] to obtain
//! a fresh-or-cached [`AnalysisResult`]; the manager handles staleness checks,
//! up to three fetch attempts with exponential back-off, and graceful fallback
//! to the previous cache on transient failure.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use monitor_core::error::MonitorError;
use monitor_data::analysis::{analyze_usage, AnalysisResult};

// ── Defaults ──────────────────────────────────────────────────────────────────

/// Default cache TTL in seconds (mirrors Python's 30 s interval).
pub const DEFAULT_CACHE_TTL_SECS: u64 = 30;

/// Default look-back window in hours (8 days, matches Python's 192 h).
pub const DEFAULT_HOURS_BACK: u64 = 192;

/// Maximum number of fetch attempts before giving up and returning stale data.
const MAX_RETRY_ATTEMPTS: u32 = 3;

// ── AnalysisFetcher trait ────────────────────────────────────────────────────

/// Abstraction over the analysis pipeline fetch, enabling mock injection in tests.
pub trait AnalysisFetcher {
    fn fetch(
        &self,
        hours_back: u64,
        data_path: Option<&str>,
    ) -> Result<AnalysisResult, MonitorError>;
}

/// Default fetcher that calls the real [`analyze_usage`] pipeline with
/// panic-catching.
pub struct DefaultFetcher;

impl AnalysisFetcher for DefaultFetcher {
    fn fetch(
        &self,
        hours_back: u64,
        data_path: Option<&str>,
    ) -> Result<AnalysisResult, MonitorError> {
        let data_path = data_path.map(|s| s.to_string());
        std::panic::catch_unwind(AssertUnwindSafe(move || {
            analyze_usage(Some(hours_back), false, data_path.as_deref(), true)
        }))
        .map_err(|e| {
            let msg = e
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| e.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            MonitorError::AnalysisPanic(msg)
        })
    }
}

// ── DataManager ───────────────────────────────────────────────────────────────

/// TTL-cached wrapper around the full analysis pipeline.
///
/// # Example
/// ```no_run
/// use monitor_runtime::data_manager::DataManager;
///
/// let mut mgr = DataManager::new(30, 192, None);
/// if let Some(result) = mgr.get_data(false) {
///     println!("total tokens: {}", result.total_tokens);
/// }
/// ```
pub struct DataManager<F: AnalysisFetcher = DefaultFetcher> {
    /// The fetcher used to obtain fresh analysis results.
    fetcher: F,
    /// Maximum age of cached data before it is considered stale.
    cache_ttl: Duration,
    /// Hours of history to analyse on each fresh fetch.
    hours_back: u64,
    /// Optional override for the JSONL data directory.
    data_path: Option<String>,
    /// Most recently fetched analysis result (wrapped in `Arc` to avoid
    /// expensive clones when sharing with the orchestrator channel).
    cache: Option<Arc<AnalysisResult>>,
    /// When the cache was last populated.
    cache_timestamp: Option<Instant>,
    /// The last error encountered during a fetch attempt.
    last_error: Option<MonitorError>,
    /// When the last *successful* fetch completed.
    last_successful_fetch: Option<Instant>,
}

impl DataManager {
    /// Create a new manager with the default analysis fetcher.
    ///
    /// # Parameters
    /// - `cache_ttl_secs` – seconds before cached data is considered stale.
    /// - `hours_back`     – look-back window forwarded to `analyze_usage`.
    /// - `data_path`      – optional path override for JSONL discovery.
    pub fn new(cache_ttl_secs: u64, hours_back: u64, data_path: Option<String>) -> Self {
        Self::with_fetcher(cache_ttl_secs, hours_back, data_path, DefaultFetcher)
    }
}

impl<F: AnalysisFetcher> DataManager<F> {
    /// Create a manager with a custom [`AnalysisFetcher`] implementation.
    pub fn with_fetcher(
        cache_ttl_secs: u64,
        hours_back: u64,
        data_path: Option<String>,
        fetcher: F,
    ) -> Self {
        Self {
            fetcher,
            cache_ttl: Duration::from_secs(cache_ttl_secs),
            hours_back,
            data_path,
            cache: None,
            cache_timestamp: None,
            last_error: None,
            last_successful_fetch: None,
        }
    }

    // ── Public API ────────────────────────────────────────────────────────

    /// Return analysis data, using the cache when it is still valid.
    ///
    /// Returns an `Arc<AnalysisResult>` so that callers can share the result
    /// cheaply without cloning the underlying data.
    ///
    /// When `force_refresh` is `true` the cache is bypassed and a fresh fetch
    /// is always attempted. On fetch failure the previous cache (if any) is
    /// returned as a best-effort fallback.
    ///
    /// The fetch is retried up to [`MAX_RETRY_ATTEMPTS`] times with
    /// exponential back-off (0 ms → 100 ms → 200 ms).
    pub fn get_data(&mut self, force_refresh: bool) -> Option<Arc<AnalysisResult>> {
        if !force_refresh && self.is_cache_valid() {
            tracing::debug!("returning cached analysis result");
            return self.cache.clone();
        }

        match self.fetch_with_retry() {
            Ok(result) => {
                tracing::debug!(
                    entries = result.entries_count,
                    total_tokens = result.total_tokens,
                    "analysis cache updated"
                );
                let arc = Arc::new(result);
                self.cache = Some(Arc::clone(&arc));
                self.cache_timestamp = Some(Instant::now());
                self.last_successful_fetch = Some(Instant::now());
                self.last_error = None;
                Some(arc)
            }
            Err(e) => {
                tracing::warn!(error = %e, "fetch failed; falling back to cached data");
                self.last_error = Some(e);
                self.cache.clone()
            }
        }
    }

    /// Discard the current cache, forcing the next [`get_data`] call to fetch.
    pub fn invalidate_cache(&mut self) {
        self.cache = None;
        self.cache_timestamp = None;
        tracing::debug!("cache invalidated");
    }

    /// Age of the current cache entry, or `None` if no data has been fetched.
    pub fn cache_age(&self) -> Option<Duration> {
        self.cache_timestamp.map(|ts| ts.elapsed())
    }

    /// The last fetch error, or `None` if the most recent fetch succeeded.
    pub fn last_error(&self) -> Option<&MonitorError> {
        self.last_error.as_ref()
    }

    // ── Private helpers ───────────────────────────────────────────────────

    /// `true` when the cache holds data that is still within its TTL.
    fn is_cache_valid(&self) -> bool {
        match (&self.cache, self.cache_timestamp) {
            (Some(_), Some(ts)) => ts.elapsed() < self.cache_ttl,
            _ => false,
        }
    }

    /// Attempt up to [`MAX_RETRY_ATTEMPTS`] fetches with exponential back-off.
    ///
    /// Back-off schedule: attempt 1 → 0 ms, attempt 2 → 100 ms, attempt 3 → 200 ms.
    fn fetch_with_retry(&mut self) -> Result<AnalysisResult, MonitorError> {
        let mut last_err = MonitorError::AnalysisPanic("no attempts made".to_string());

        for attempt in 0..MAX_RETRY_ATTEMPTS {
            if attempt > 0 {
                let sleep_ms = (attempt as u64) * 100;
                tracing::debug!(attempt, sleep_ms, "retrying fetch after back-off");
                thread::sleep(Duration::from_millis(sleep_ms));
            }

            match self.fetch_fresh() {
                Ok(result) => return Ok(result),
                Err(e) => {
                    tracing::warn!(attempt, error = %e, "fetch attempt failed");
                    last_err = e;
                }
            }
        }

        Err(last_err)
    }

    /// Call the fetcher with this manager's configuration.
    fn fetch_fresh(&self) -> Result<AnalysisResult, MonitorError> {
        self.fetcher
            .fetch(self.hours_back, self.data_path.as_deref())
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_data::analysis::AnalysisMetadata;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    /// Helper: create a DataManager pointing at a non-existent path so that
    /// `analyze_usage` returns an empty result quickly (no I/O errors, just
    /// empty blocks). We use a temp dir that is immediately dropped so it is
    /// guaranteed empty.
    fn make_manager(ttl_secs: u64) -> DataManager {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().to_str().unwrap().to_string();
        let mgr = DataManager::new(ttl_secs, 24, Some(path));
        drop(dir);
        mgr
    }

    /// Returns a DataManager + TempDir.  The TempDir MUST be kept alive for
    /// the duration of the test (otherwise the directory is deleted before
    /// analyze_usage runs).
    fn make_manager_with_dir(ttl_secs: u64) -> (DataManager, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().to_str().unwrap().to_string();
        let mgr = DataManager::new(ttl_secs, 24, Some(path));
        (mgr, dir)
    }

    fn empty_result() -> AnalysisResult {
        AnalysisResult {
            blocks: vec![],
            metadata: AnalysisMetadata {
                generated_at: "2024-01-01T00:00:00Z".to_string(),
                hours_analyzed: Some(24),
                entries_processed: 0,
                blocks_created: 0,
                limits_detected: 0,
                load_time_seconds: 0.0,
                transform_time_seconds: 0.0,
            },
            entries_count: 0,
            total_tokens: 0,
            total_cost: 0.0,
        }
    }

    // ── Mock fetcher for retry/backoff testing ────────────────────────────

    /// A mock fetcher that fails `fail_count` times, then succeeds.
    struct FailThenSucceedFetcher {
        fail_count: u32,
        call_count: Arc<AtomicU32>,
    }

    impl FailThenSucceedFetcher {
        fn new(fail_count: u32) -> (Self, Arc<AtomicU32>) {
            let call_count = Arc::new(AtomicU32::new(0));
            (
                Self {
                    fail_count,
                    call_count: Arc::clone(&call_count),
                },
                call_count,
            )
        }
    }

    impl AnalysisFetcher for FailThenSucceedFetcher {
        fn fetch(
            &self,
            _hours_back: u64,
            _data_path: Option<&str>,
        ) -> Result<AnalysisResult, MonitorError> {
            let n = self.call_count.fetch_add(1, Ordering::SeqCst);
            if n < self.fail_count {
                Err(MonitorError::AnalysisPanic(format!(
                    "mock failure #{}",
                    n + 1
                )))
            } else {
                Ok(empty_result())
            }
        }
    }

    /// A mock fetcher that always fails.
    struct AlwaysFailFetcher {
        call_count: Arc<AtomicU32>,
    }

    impl AlwaysFailFetcher {
        fn new() -> (Self, Arc<AtomicU32>) {
            let call_count = Arc::new(AtomicU32::new(0));
            (
                Self {
                    call_count: Arc::clone(&call_count),
                },
                call_count,
            )
        }
    }

    impl AnalysisFetcher for AlwaysFailFetcher {
        fn fetch(
            &self,
            _hours_back: u64,
            _data_path: Option<&str>,
        ) -> Result<AnalysisResult, MonitorError> {
            self.call_count.fetch_add(1, Ordering::SeqCst);
            Err(MonitorError::AnalysisPanic("always fails".to_string()))
        }
    }

    // ── cache miss on first call ──────────────────────────────────────────

    #[test]
    fn test_cache_miss_on_first_call() {
        let (mgr, _dir) = make_manager_with_dir(30);

        // No cache yet.
        assert!(!mgr.is_cache_valid());
        assert!(mgr.cache_age().is_none());
        assert!(mgr.last_error().is_none());
    }

    // ── cache valid within TTL ────────────────────────────────────────────

    #[test]
    fn test_cache_valid_within_ttl() {
        let (mut mgr, _dir) = make_manager_with_dir(30);

        // First call: populates the cache.
        let first = mgr.get_data(false);
        assert!(first.is_some());

        // Snapshot the entry count from the first call.
        let first_entries = first.map(|r| r.entries_count);

        // Second call within TTL: should return the cached value (not a fresh fetch).
        let second = mgr.get_data(false);
        assert_eq!(second.map(|r| r.entries_count), first_entries);

        // Cache age should be very small (sub-second in a test).
        let age = mgr.cache_age().expect("cache age is Some after population");
        assert!(age < Duration::from_secs(5));
    }

    // ── cache expired after TTL ───────────────────────────────────────────

    #[test]
    fn test_cache_expired() {
        // TTL of 0 means the cache expires immediately.
        let (mut mgr, _dir) = make_manager_with_dir(0);

        // Populate cache.
        mgr.get_data(false);
        assert!(mgr.cache.is_some());

        // With TTL=0 the cache is always considered stale.
        assert!(!mgr.is_cache_valid());

        // Next call should trigger a fresh fetch.
        let result = mgr.get_data(false);
        assert!(result.is_some());
    }

    // ── manual cache invalidation ─────────────────────────────────────────

    #[test]
    fn test_invalidate_cache() {
        let (mut mgr, _dir) = make_manager_with_dir(30);

        mgr.get_data(false);
        assert!(mgr.cache.is_some());
        assert!(mgr.cache_timestamp.is_some());

        mgr.invalidate_cache();
        assert!(mgr.cache.is_none());
        assert!(mgr.cache_timestamp.is_none());
        assert!(mgr.cache_age().is_none());
    }

    // ── cache_age returns correct duration ────────────────────────────────

    #[test]
    fn test_cache_age() {
        let (mut mgr, _dir) = make_manager_with_dir(30);

        assert!(mgr.cache_age().is_none());

        mgr.get_data(false);

        let age = mgr.cache_age().expect("age is Some after first fetch");
        // Should be very small in a test environment.
        assert!(age < Duration::from_secs(5));
    }

    // ── force_refresh bypasses valid cache ────────────────────────────────

    #[test]
    fn test_force_refresh_bypasses_cache() {
        let (mut mgr, _dir) = make_manager_with_dir(60);

        mgr.get_data(false);
        let ts1 = mgr.cache_timestamp.unwrap();

        // Sleep briefly to ensure timestamps differ.
        thread::sleep(Duration::from_millis(10));

        mgr.get_data(true);
        let ts2 = mgr.cache_timestamp.unwrap();

        // Cache timestamp must have been updated.
        assert!(ts2 > ts1);
    }

    // ── last_error is None on success ─────────────────────────────────────

    #[test]
    fn test_no_error_on_success() {
        let (mut mgr, _dir) = make_manager_with_dir(30);
        mgr.get_data(false);
        assert!(mgr.last_error().is_none());
    }

    // ── make_manager (drop-dir variant) still constructs OK ───────────────

    #[test]
    fn test_make_manager_constructs() {
        let mgr = make_manager(30);
        assert!(mgr.cache.is_none());
        assert_eq!(mgr.hours_back, 24);
        assert_eq!(mgr.cache_ttl, Duration::from_secs(30));
    }

    // ── Retry/backoff: succeed after N failures ──────────────────────────

    #[test]
    fn test_retry_succeeds_after_failures() {
        let (fetcher, call_count) = FailThenSucceedFetcher::new(2);
        let mut mgr = DataManager::with_fetcher(30, 24, None, fetcher);

        let result = mgr.get_data(false);
        assert!(
            result.is_some(),
            "should succeed after 2 failures + 1 success"
        );
        assert_eq!(
            call_count.load(Ordering::SeqCst),
            3,
            "expected 3 fetch attempts"
        );
        assert!(
            mgr.last_error().is_none(),
            "error should be cleared on success"
        );
    }

    #[test]
    fn test_retry_succeeds_on_first_attempt() {
        let (fetcher, call_count) = FailThenSucceedFetcher::new(0);
        let mut mgr = DataManager::with_fetcher(30, 24, None, fetcher);

        let result = mgr.get_data(false);
        assert!(result.is_some());
        assert_eq!(
            call_count.load(Ordering::SeqCst),
            1,
            "should succeed on first attempt"
        );
    }

    // ── Retry/backoff: all attempts fail ─────────────────────────────────

    #[test]
    fn test_retry_all_attempts_fail_returns_none() {
        let (fetcher, call_count) = AlwaysFailFetcher::new();
        let mut mgr = DataManager::with_fetcher(30, 24, None, fetcher);

        let result = mgr.get_data(false);
        assert!(
            result.is_none(),
            "should return None when all retries fail and no cache"
        );
        assert_eq!(
            call_count.load(Ordering::SeqCst),
            MAX_RETRY_ATTEMPTS,
            "should attempt exactly MAX_RETRY_ATTEMPTS times"
        );
        assert!(mgr.last_error().is_some(), "should record the last error");
    }

    #[test]
    fn test_retry_all_fail_falls_back_to_stale_cache() {
        let (fetcher, call_count) = FailThenSucceedFetcher::new(0);
        let mut mgr = DataManager::with_fetcher(0, 24, None, fetcher);

        // Populate cache with a successful fetch.
        let first = mgr.get_data(false);
        assert!(first.is_some());
        assert_eq!(call_count.load(Ordering::SeqCst), 1);

        // Now swap to an always-failing fetcher by creating a new manager
        // that already has a cache entry. We can test via a different approach:
        // use TTL=0 so cache is always stale, but the fallback should still
        // return the cached value.
        let (failing_fetcher, fail_count) = AlwaysFailFetcher::new();
        let mut failing_mgr = DataManager::with_fetcher(0, 24, None, failing_fetcher);

        // Manually seed the cache from the previous result.
        failing_mgr.cache = first.clone();
        failing_mgr.cache_timestamp = Some(Instant::now());

        // Now get_data with TTL=0 (stale) + always-failing fetcher = fallback to cache.
        let fallback = failing_mgr.get_data(false);
        assert!(fallback.is_some(), "should fall back to stale cache");
        assert_eq!(fail_count.load(Ordering::SeqCst), MAX_RETRY_ATTEMPTS);
        assert!(failing_mgr.last_error().is_some());
    }

    // ── Retry/backoff: timing ────────────────────────────────────────────

    #[test]
    fn test_retry_backoff_timing() {
        let (fetcher, call_count) = FailThenSucceedFetcher::new(2);
        let mut mgr = DataManager::with_fetcher(30, 24, None, fetcher);

        let start = Instant::now();
        let result = mgr.get_data(false);
        let elapsed = start.elapsed();

        assert!(result.is_some());
        assert_eq!(call_count.load(Ordering::SeqCst), 3);

        // Backoff: attempt 1 → 0ms, attempt 2 → 100ms, attempt 3 → 200ms.
        // Total minimum backoff = 100 + 200 = 300ms.
        assert!(
            elapsed >= Duration::from_millis(250),
            "expected >= 250ms of backoff, got {:?}",
            elapsed
        );
    }
}
