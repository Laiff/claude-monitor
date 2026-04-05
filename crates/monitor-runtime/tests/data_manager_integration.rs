//! Integration tests for the DataManager with real JSONL fixture data.
//!
//! Unlike the unit tests in `data_manager.rs` (which use mock fetchers and
//! empty temp dirs), these tests exercise the full analysis pipeline via
//! `DefaultFetcher` against real fixture JSONL files.

use std::io::Write;
use std::time::Duration;

use monitor_runtime::data_manager::DataManager;
use tempfile::TempDir;

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Generate a recent ISO-8601 timestamp offset by `hours_ago` from now.
fn recent_timestamp(hours_ago: i64) -> String {
    let ts = chrono::Utc::now() - chrono::Duration::hours(hours_ago);
    ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Create a temp dir with multiple JSONL entries using recent timestamps
/// so they pass the `hours_back` filter.
fn fixture_dir() -> TempDir {
    let dir = TempDir::new().expect("temp dir");

    let entries = [
        format!(
            r#"{{"timestamp":"{}","input_tokens":1500,"output_tokens":800,"cache_creation_input_tokens":200,"cache_read_input_tokens":100,"model":"claude-3-5-sonnet-20241022","message_id":"msg-dm-001","requestId":"req-dm-001","costUSD":0.015}}"#,
            recent_timestamp(3)
        ),
        format!(
            r#"{{"timestamp":"{}","input_tokens":2000,"output_tokens":1200,"cache_creation_input_tokens":0,"cache_read_input_tokens":500,"model":"claude-3-5-sonnet-20241022","message_id":"msg-dm-002","requestId":"req-dm-002","costUSD":0.022}}"#,
            recent_timestamp(2)
        ),
        format!(
            r#"{{"timestamp":"{}","input_tokens":1000,"output_tokens":600,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"model":"claude-3-haiku-20240307","message_id":"msg-dm-003","requestId":"req-dm-003","costUSD":0.008}}"#,
            recent_timestamp(1)
        ),
    ];

    let mut f = std::fs::File::create(dir.path().join("usage.jsonl")).expect("create file");
    for entry in &entries {
        writeln!(f, "{}", entry).expect("write entry");
    }

    dir
}

// ── Tests ────────────────────────────────────────────────────────────────────

/// First get_data call should populate the cache with real analysis data.
#[test]
fn test_data_manager_loads_fixture_data() {
    let dir = fixture_dir();
    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(30, 192, Some(path));

    let result = mgr.get_data(false);
    assert!(result.is_some(), "expected data from fixture JSONL");

    let analysis = result.unwrap();
    assert_eq!(analysis.entries_count, 3, "expected 3 entries");
    assert!(analysis.total_tokens > 0, "expected positive total tokens");
    assert!(analysis.total_cost > 0.0, "expected positive cost");
    assert!(!analysis.blocks.is_empty(), "expected session blocks");
}

/// Cache should return the same Arc without re-fetching.
#[test]
fn test_data_manager_caching_returns_same_arc() {
    let dir = fixture_dir();
    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(60, 192, Some(path));

    let first = mgr.get_data(false).expect("first fetch");
    let second = mgr.get_data(false).expect("second fetch (cached)");

    // Same Arc pointer means the cache was used (no re-fetch).
    assert!(
        std::sync::Arc::ptr_eq(&first, &second),
        "expected same Arc from cache"
    );
}

/// force_refresh should produce a new Arc even within TTL.
#[test]
fn test_data_manager_force_refresh_creates_new_arc() {
    let dir = fixture_dir();
    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(60, 192, Some(path));

    let first = mgr.get_data(false).expect("first fetch");
    let refreshed = mgr.get_data(true).expect("force refreshed");

    // Force refresh creates a new Arc.
    assert!(
        !std::sync::Arc::ptr_eq(&first, &refreshed),
        "expected new Arc after force refresh"
    );
    // But the data should be equivalent.
    assert_eq!(first.entries_count, refreshed.entries_count);
}

/// Cache invalidation should cause the next call to re-fetch.
#[test]
fn test_data_manager_invalidate_then_refetch() {
    let dir = fixture_dir();
    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(60, 192, Some(path));

    let first = mgr.get_data(false).expect("first fetch");
    mgr.invalidate_cache();
    let refetched = mgr.get_data(false).expect("re-fetch after invalidation");

    assert!(
        !std::sync::Arc::ptr_eq(&first, &refetched),
        "expected new Arc after cache invalidation"
    );
}

/// An empty data directory should produce empty analysis results (not an error).
#[test]
fn test_data_manager_empty_dir() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(30, 192, Some(path));

    let result = mgr.get_data(false);
    assert!(result.is_some(), "empty dir should still produce a result");

    let analysis = result.unwrap();
    assert_eq!(analysis.entries_count, 0);
    assert_eq!(analysis.total_tokens, 0);
    assert!(analysis.blocks.is_empty());
}

/// Multiple JSONL files should all be discovered and merged.
#[test]
fn test_data_manager_multiple_files() {
    let dir = TempDir::new().expect("temp dir");

    let entry_a = format!(
        r#"{{"timestamp":"{}","input_tokens":1000,"output_tokens":500,"model":"claude-3-5-sonnet-20241022","message_id":"msg-multi-a","requestId":"req-multi-a","costUSD":0.01}}"#,
        recent_timestamp(2)
    );
    let entry_b = format!(
        r#"{{"timestamp":"{}","input_tokens":2000,"output_tokens":1000,"model":"claude-3-5-sonnet-20241022","message_id":"msg-multi-b","requestId":"req-multi-b","costUSD":0.02}}"#,
        recent_timestamp(1)
    );

    let mut f1 = std::fs::File::create(dir.path().join("a.jsonl")).unwrap();
    writeln!(f1, "{}", entry_a).unwrap();

    let mut f2 = std::fs::File::create(dir.path().join("b.jsonl")).unwrap();
    writeln!(f2, "{}", entry_b).unwrap();

    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(30, 192, Some(path));

    let result = mgr.get_data(false).expect("should load data");
    assert_eq!(result.entries_count, 2, "expected entries from both files");
}

/// cache_age should return None before any fetch and Some after.
#[test]
fn test_data_manager_cache_age_lifecycle() {
    let dir = fixture_dir();
    let path = dir.path().to_str().unwrap().to_string();
    let mut mgr = DataManager::new(30, 192, Some(path));

    assert!(mgr.cache_age().is_none(), "no age before first fetch");

    mgr.get_data(false);

    let age = mgr.cache_age().expect("age should be Some after fetch");
    assert!(age < Duration::from_secs(5), "age should be recent");
}
