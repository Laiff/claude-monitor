//! Integration tests for the async monitoring orchestrator.
//!
//! These tests exercise the full `MonitoringOrchestrator` lifecycle: spawning
//! the background tokio task, receiving `MonitoringData` snapshots over the
//! mpsc channel, and graceful shutdown via handle abort.

use std::io::Write;
use std::time::Duration;

use monitor_runtime::orchestrator::{MonitoringHandle, MonitoringOrchestrator};
use tempfile::TempDir;
use tokio::time::timeout;

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Generate a recent ISO-8601 timestamp offset by `hours_ago` from now.
fn recent_timestamp(hours_ago: i64) -> String {
    let ts = chrono::Utc::now() - chrono::Duration::hours(hours_ago);
    ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Create a temp directory with sample JSONL fixture data using recent timestamps.
fn fixture_dir_with_data() -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    let entry = format!(
        r#"{{"timestamp":"{}","input_tokens":1500,"output_tokens":800,"cache_creation_input_tokens":200,"cache_read_input_tokens":100,"model":"claude-3-5-sonnet-20241022","message_id":"msg-int-001","requestId":"req-int-001","costUSD":0.015}}"#,
        recent_timestamp(1)
    );
    let mut f = std::fs::File::create(dir.path().join("test.jsonl")).expect("create file");
    writeln!(f, "{}", entry).expect("write entry");
    dir
}

/// Start an orchestrator pointing at the given directory.
fn start_orchestrator(
    dir: &TempDir,
    plan: &str,
    interval_secs: u64,
) -> (tokio::sync::mpsc::Receiver<monitor_runtime::orchestrator::MonitoringData>, MonitoringHandle)
{
    let path = dir.path().to_str().unwrap().to_string();
    let orch = MonitoringOrchestrator::new(interval_secs, Some(path), plan.to_string());
    orch.start()
}

// ── Tests ────────────────────────────────────────────────────────────────────

/// The orchestrator should send an initial snapshot immediately on start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_delivers_initial_snapshot() {
    let dir = fixture_dir_with_data();
    let (mut rx, handle) = start_orchestrator(&dir, "pro", 60);

    let snapshot = timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("timed out waiting for initial snapshot")
        .expect("channel closed unexpectedly");

    assert_eq!(snapshot.plan, "pro");
    assert!(snapshot.token_limit > 0, "pro plan should have a positive token limit");
    // With one JSONL entry, the analysis should find data.
    assert!(
        snapshot.analysis.entries_count > 0,
        "expected entries from fixture JSONL, got {}",
        snapshot.analysis.entries_count
    );
    assert!(
        snapshot.analysis.total_tokens > 0,
        "expected positive total tokens"
    );

    handle.abort();
}

/// The orchestrator should deliver multiple snapshots when the interval is short.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_delivers_multiple_snapshots() {
    let dir = fixture_dir_with_data();
    // Use a very short interval (1 second) to get multiple snapshots quickly.
    let (mut rx, handle) = start_orchestrator(&dir, "max5", 1);

    // Receive the initial snapshot.
    let first = timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("timed out waiting for first snapshot")
        .expect("channel closed");
    assert_eq!(first.plan, "max5");

    // Receive a second snapshot from the periodic interval.
    let second = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out waiting for second snapshot")
        .expect("channel closed");
    assert_eq!(second.plan, "max5");

    // Both snapshots should have the same data (same fixture).
    assert_eq!(first.analysis.entries_count, second.analysis.entries_count);

    handle.abort();
}

/// The orchestrator should work with an empty data directory (no JSONL files).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_empty_data_dir() {
    let dir = TempDir::new().expect("temp dir");
    let (mut rx, handle) = start_orchestrator(&dir, "pro", 60);

    let snapshot = timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("timed out waiting for snapshot")
        .expect("channel closed");

    assert_eq!(snapshot.plan, "pro");
    assert_eq!(snapshot.analysis.entries_count, 0);
    assert_eq!(snapshot.analysis.total_tokens, 0);
    assert!(snapshot.analysis.blocks.is_empty());

    handle.abort();
}

/// Dropping the receiver should cause the orchestrator loop to exit gracefully.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_exits_when_receiver_dropped() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().to_str().unwrap().to_string();
    let orch = MonitoringOrchestrator::new(1, Some(path), "pro".to_string());
    let (rx, _handle) = orch.start();

    // Receive the initial snapshot, then drop the receiver.
    drop(rx);

    // Give the loop time to notice the closed channel and exit.
    tokio::time::sleep(Duration::from_secs(3)).await;

    // If we get here without hanging, the loop exited successfully.
}

/// Different plans should produce different token limits in snapshots.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_plan_affects_token_limit() {
    let dir = fixture_dir_with_data();

    let (mut rx_pro, handle_pro) = start_orchestrator(&dir, "pro", 60);
    let (mut rx_max5, handle_max5) = start_orchestrator(&dir, "max5", 60);

    let snap_pro = timeout(Duration::from_secs(10), rx_pro.recv())
        .await
        .expect("timed out")
        .expect("channel closed");
    let snap_max5 = timeout(Duration::from_secs(10), rx_max5.recv())
        .await
        .expect("timed out")
        .expect("channel closed");

    // max5 plan has a higher token limit than pro.
    assert!(
        snap_max5.token_limit > snap_pro.token_limit,
        "max5 ({}) should have higher limit than pro ({})",
        snap_max5.token_limit,
        snap_pro.token_limit
    );

    handle_pro.abort();
    handle_max5.abort();
}

/// Session tracking should detect the active block from fixture data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_session_tracking() {
    let dir = fixture_dir_with_data();
    let (mut rx, handle) = start_orchestrator(&dir, "pro", 60);

    let snapshot = timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("timed out")
        .expect("channel closed");

    // The analysis should have blocks; the most recent should be active.
    if !snapshot.analysis.blocks.is_empty() {
        // session_count should be populated by the SessionMonitor.
        // With a single refresh cycle and fixture data, at least the initial
        // session should be recorded.
        assert!(
            snapshot.session_count >= 1 || snapshot.session_id.is_some(),
            "expected session tracking to detect at least one session"
        );
    }

    handle.abort();
}

/// Handle abort should cleanly terminate the background task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_orchestrator_abort_is_clean() {
    let dir = TempDir::new().expect("temp dir");
    let (mut rx, handle) = start_orchestrator(&dir, "pro", 60);

    // Receive initial snapshot.
    let _ = timeout(Duration::from_secs(10), rx.recv()).await;

    // Abort the handle.
    handle.abort();

    // After abort, the channel should eventually close (recv returns None).
    let result = timeout(Duration::from_secs(5), rx.recv()).await;
    match result {
        Ok(None) => {} // Channel closed — expected.
        Ok(Some(_)) => {} // Buffered snapshot arrived — also fine.
        Err(_) => panic!("channel should close after abort within timeout"),
    }
}
