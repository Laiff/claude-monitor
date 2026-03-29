//! End-to-end integration tests for the JSONL → blocks → aggregation pipeline.
//!
//! These tests exercise the full data pipeline across reader, analyzer, and
//! aggregator modules using fixture JSONL files from the workspace root.

use monitor_data::aggregator::UsageAggregator;
use monitor_data::analysis::analyze_usage;
use monitor_data::analyzer::SessionAnalyzer;
use monitor_data::reader::{find_jsonl_files, load_usage_entries};

use monitor_core::models::CostMode;

use std::path::{Path, PathBuf};

/// Resolve the workspace-root `tests/fixtures/` directory.
fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .canonicalize()
        .expect("fixtures directory must exist")
}

// ── Full pipeline: JSONL → entries → blocks → aggregation ────────────────────

#[test]
fn test_full_pipeline_from_fixture() {
    let fixture = fixtures_dir();

    // Step 1: Discover JSONL files.
    let files = find_jsonl_files(&fixture);
    assert!(
        files.len() >= 2,
        "expected at least 2 fixture JSONL files, found {}",
        files.len()
    );

    // Step 2: Load and parse entries.
    let (entries, _) = load_usage_entries(
        Some(fixture.to_str().unwrap()),
        None,
        CostMode::Auto,
        false,
    );
    assert!(
        !entries.is_empty(),
        "expected entries from fixture JSONL files"
    );

    // Entries must be sorted by timestamp.
    for window in entries.windows(2) {
        assert!(
            window[0].timestamp <= window[1].timestamp,
            "entries must be sorted: {} > {}",
            window[0].timestamp,
            window[1].timestamp,
        );
    }

    // Step 3: Build session blocks.
    let analyzer = SessionAnalyzer::new(5);
    let blocks = analyzer.transform_to_blocks(&entries);
    assert!(
        !blocks.is_empty(),
        "expected session blocks from fixture entries"
    );

    // Real blocks should contain entries.
    let real_blocks: Vec<_> = blocks.iter().filter(|b| !b.is_gap).collect();
    assert!(!real_blocks.is_empty());
    for block in &real_blocks {
        assert!(!block.entries.is_empty(), "real blocks must have entries");
        assert!(
            block.token_counts.input_tokens > 0,
            "real blocks must have input tokens"
        );
    }

    // Step 4: Aggregate daily.
    let daily = UsageAggregator::aggregate_from_blocks(&blocks, "daily");
    assert!(!daily.is_empty(), "expected daily aggregation periods");

    // Verify token totals are consistent: sum of daily must equal sum of entries.
    let totals = UsageAggregator::calculate_totals(&daily);
    let entry_input_sum: u64 = entries.iter().map(|e| e.input_tokens).sum();
    let entry_output_sum: u64 = entries.iter().map(|e| e.output_tokens).sum();
    assert_eq!(totals.input_tokens, entry_input_sum);
    assert_eq!(totals.output_tokens, entry_output_sum);
    assert_eq!(totals.count as usize, entries.len());
}

// ── analyze_usage integration ────────────────────────────────────────────────

#[test]
fn test_analyze_usage_with_fixture_data() {
    let fixture = fixtures_dir();

    let result = analyze_usage(None, false, Some(fixture.to_str().unwrap()), true);

    assert!(result.entries_count > 0, "expected entries from fixtures");
    assert!(!result.blocks.is_empty(), "expected blocks");

    // total_tokens should equal sum across all blocks.
    let block_sum: u64 = result.blocks.iter().map(|b| b.total_tokens()).sum();
    assert_eq!(result.total_tokens, block_sum);

    // total_cost should be positive for real data.
    assert!(result.total_cost > 0.0, "expected positive cost");

    // Metadata should be populated.
    assert_eq!(result.metadata.entries_processed, result.entries_count);
    assert_eq!(result.metadata.blocks_created, result.blocks.len());
}

// ── analyze_usage with limit detection ───────────────────────────────────────

#[test]
fn test_analyze_usage_detects_limits_from_fixture() {
    let fixture = fixtures_dir();

    let result = analyze_usage(None, false, Some(fixture.to_str().unwrap()), true);

    // The sample_with_limits.jsonl fixture has 2 limit messages.
    assert!(
        result.metadata.limits_detected >= 2,
        "expected at least 2 limit detections, got {}",
        result.metadata.limits_detected
    );

    // At least one block should have limit messages attached.
    let blocks_with_limits: Vec<_> = result
        .blocks
        .iter()
        .filter(|b| !b.limit_messages.is_empty())
        .collect();
    assert!(
        !blocks_with_limits.is_empty(),
        "expected some blocks to have limit messages"
    );
}

// ── Multi-model aggregation ──────────────────────────────────────────────────

#[test]
fn test_pipeline_tracks_multiple_models() {
    let fixture = fixtures_dir();

    let (entries, _) = load_usage_entries(
        Some(fixture.to_str().unwrap()),
        None,
        CostMode::Auto,
        false,
    );

    let analyzer = SessionAnalyzer::new(5);
    let blocks = analyzer.transform_to_blocks(&entries);

    // The fixture contains both sonnet and haiku models.
    let all_models: std::collections::HashSet<String> = blocks
        .iter()
        .filter(|b| !b.is_gap)
        .flat_map(|b| b.models.iter().cloned())
        .collect();

    assert!(
        all_models.len() >= 2,
        "expected at least 2 different models, got {:?}",
        all_models
    );
}

// ── Monthly aggregation ──────────────────────────────────────────────────────

#[test]
fn test_monthly_aggregation_from_fixture() {
    let fixture = fixtures_dir();

    let (entries, _) = load_usage_entries(
        Some(fixture.to_str().unwrap()),
        None,
        CostMode::Auto,
        false,
    );

    let monthly = UsageAggregator::aggregate_monthly(&entries);
    assert!(!monthly.is_empty());

    // All fixture data is in 2024-01, so there should be exactly one month.
    assert_eq!(monthly.len(), 1);
    assert_eq!(monthly[0].period_key, "2024-01");
    assert_eq!(monthly[0].stats.count as usize, entries.len());
}

// ── Deduplication across files ───────────────────────────────────────────────

#[test]
fn test_deduplication_across_fixture_files() {
    use std::io::Write;
    let dir = tempfile::TempDir::new().unwrap();

    // Write the same entry to two separate files.
    let entry = r#"{"timestamp":"2024-01-15T10:00:00Z","input_tokens":100,"output_tokens":50,"model":"claude-3-5-sonnet-20241022","message_id":"dup-msg","requestId":"dup-req"}"#;

    let mut f1 = std::fs::File::create(dir.path().join("a.jsonl")).unwrap();
    writeln!(f1, "{}", entry).unwrap();

    let mut f2 = std::fs::File::create(dir.path().join("b.jsonl")).unwrap();
    writeln!(f2, "{}", entry).unwrap();

    let (entries, _) = load_usage_entries(
        Some(dir.path().to_str().unwrap()),
        None,
        CostMode::Auto,
        false,
    );

    // Duplicate should be removed: only 1 entry expected.
    assert_eq!(entries.len(), 1);
}

// ── Gap block insertion ──────────────────────────────────────────────────────

#[test]
fn test_gap_blocks_inserted_for_long_breaks() {
    let fixture = fixtures_dir();

    let (entries, _) = load_usage_entries(
        Some(fixture.to_str().unwrap()),
        None,
        CostMode::Auto,
        false,
    );

    let analyzer = SessionAnalyzer::new(5);
    let blocks = analyzer.transform_to_blocks(&entries);

    let gap_blocks: Vec<_> = blocks.iter().filter(|b| b.is_gap).collect();

    // The fixture data spans 10:00 → 21:30 on Jan 15 and 09:00 on Jan 16.
    // With 5-hour windows, there should be at least one gap.
    assert!(
        !gap_blocks.is_empty(),
        "expected gap blocks for long inactivity periods"
    );

    for gap in &gap_blocks {
        assert!(gap.entries.is_empty(), "gap blocks must have no entries");
        assert!(gap.id.starts_with("gap-"), "gap block ID must start with 'gap-'");
    }
}
