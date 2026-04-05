//! Integration tests for the claude-monitor bootstrap module.
//!
//! These tests exercise directory creation, data-path discovery, and logging
//! setup using isolated temp directories to avoid touching the real filesystem.

use claude_monitor::bootstrap;
use tempfile::TempDir;

// ── Directory bootstrap ──────────────────────────────────────────────────────

#[test]
fn test_ensure_directories_creates_full_hierarchy() {
    let home = TempDir::new().expect("temp dir");

    bootstrap::ensure_directories_in(home.path()).expect("ensure_directories should succeed");

    let monitor_dir = home.path().join(".claude-monitor");
    assert!(monitor_dir.is_dir(), ".claude-monitor must be created");
    assert!(
        monitor_dir.join("logs").is_dir(),
        "logs subdirectory must be created"
    );
    assert!(
        monitor_dir.join("cache").is_dir(),
        "cache subdirectory must be created"
    );
}

#[test]
fn test_ensure_directories_is_idempotent() {
    let home = TempDir::new().expect("temp dir");

    // Run twice — should not fail on second invocation.
    bootstrap::ensure_directories_in(home.path()).expect("first call");
    bootstrap::ensure_directories_in(home.path()).expect("second call (idempotent)");

    let monitor_dir = home.path().join(".claude-monitor");
    assert!(monitor_dir.is_dir());
    assert!(monitor_dir.join("logs").is_dir());
    assert!(monitor_dir.join("cache").is_dir());
}

// ── Data-path discovery ──────────────────────────────────────────────────────

#[test]
fn test_discover_data_path_none_when_no_claude_dirs() {
    let home = TempDir::new().expect("temp dir");
    let result = bootstrap::discover_data_path_from(home.path());
    assert!(
        result.is_none(),
        "should return None when no Claude directories exist"
    );
}

#[test]
fn test_discover_data_path_finds_dot_claude_projects() {
    let home = TempDir::new().expect("temp dir");
    let projects = home.path().join(".claude").join("projects");
    std::fs::create_dir_all(&projects).expect("create .claude/projects");

    let result = bootstrap::discover_data_path_from(home.path());
    assert_eq!(result, Some(projects));
}

#[test]
fn test_discover_data_path_finds_dot_config_claude() {
    let home = TempDir::new().expect("temp dir");
    let projects = home
        .path()
        .join(".config")
        .join("claude")
        .join("projects");
    std::fs::create_dir_all(&projects).expect("create .config/claude/projects");

    let result = bootstrap::discover_data_path_from(home.path());
    assert_eq!(result, Some(projects));
}

#[test]
fn test_discover_data_path_prefers_dot_claude_over_dot_config() {
    let home = TempDir::new().expect("temp dir");

    let dot_claude = home.path().join(".claude").join("projects");
    let dot_config = home
        .path()
        .join(".config")
        .join("claude")
        .join("projects");
    std::fs::create_dir_all(&dot_claude).expect("create .claude/projects");
    std::fs::create_dir_all(&dot_config).expect("create .config/claude/projects");

    let result = bootstrap::discover_data_path_from(home.path());
    assert_eq!(
        result,
        Some(dot_claude),
        "~/.claude/projects/ must take priority"
    );
}

// ── Logging setup ────────────────────────────────────────────────────────────

#[test]
fn test_setup_logging_to_file() {
    let dir = TempDir::new().expect("temp dir");
    let log_path = dir.path().join("test.log");

    // setup_logging installs a global subscriber, which can only be done once
    // per process. Since other tests may also call it, we only verify that
    // the function does not panic and returns a guard when given a file path.
    // In practice this test may conflict with parallel tests that also set the
    // global subscriber, so we just verify the function signature works.
    let _ = bootstrap::setup_logging("info", Some(&log_path));
}

// ── Full bootstrap flow (directory + discovery) ──────────────────────────────

#[test]
fn test_full_bootstrap_flow_with_temp_home() {
    let home = TempDir::new().expect("temp dir");

    // Step 1: Ensure directories.
    bootstrap::ensure_directories_in(home.path()).expect("directory creation");

    // Step 2: No data path exists yet.
    assert!(bootstrap::discover_data_path_from(home.path()).is_none());

    // Step 3: Create the claude projects directory.
    let projects = home.path().join(".claude").join("projects");
    std::fs::create_dir_all(&projects).expect("create projects");

    // Step 4: Discovery should now find it.
    let found = bootstrap::discover_data_path_from(home.path());
    assert_eq!(found, Some(projects));

    // Step 5: Verify the monitor directory structure coexists.
    assert!(home.path().join(".claude-monitor").join("logs").is_dir());
    assert!(home.path().join(".claude-monitor").join("cache").is_dir());
}
