//! End-to-end CLI tests for the `claude-monitor` binary.
//!
//! Uses `assert_cmd` to invoke the compiled binary as a subprocess and validate
//! argument parsing, help output, and error handling without needing a TTY.

use assert_cmd::Command;
use predicates::prelude::*;

/// Helper: build a `Command` pointing at the `claude-monitor` binary.
fn cli() -> Command {
    Command::cargo_bin("claude-monitor").expect("binary must exist")
}

// ── --help ──────────────────────────────────────────────────────────────────

#[test]
fn help_flag_prints_usage_and_exits_zero() {
    cli()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Real-time token usage monitoring"))
        .stdout(predicate::str::contains("--plan"));
}

#[test]
fn short_help_flag_also_works() {
    cli()
        .arg("-h")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage"));
}

// ── --version ───────────────────────────────────────────────────────────────

#[test]
fn version_flag_prints_version_and_exits_zero() {
    cli()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("claude-monitor"));
}

// ── Valid plan arguments ────────────────────────────────────────────────────

#[test]
fn plan_pro_is_accepted() {
    // `--plan pro` is valid; the binary will start but immediately fail
    // because there is no TTY in CI. We just check it doesn't reject the arg.
    // The exit may be non-zero due to TTY/runtime issues, but stderr should
    // NOT contain clap's "invalid value" error for --plan.
    let output = cli()
        .args(["--plan", "pro"])
        .timeout(std::time::Duration::from_secs(5))
        .output()
        .expect("process should spawn");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("invalid value") || !stderr.contains("--plan"),
        "clap should accept 'pro' as a valid plan value, stderr: {stderr}"
    );
}

#[test]
fn plan_max5_is_accepted() {
    let output = cli()
        .args(["--plan", "max5"])
        .timeout(std::time::Duration::from_secs(5))
        .output()
        .expect("process should spawn");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("invalid value") || !stderr.contains("--plan"),
        "clap should accept 'max5' as a valid plan value, stderr: {stderr}"
    );
}

#[test]
fn plan_max20_is_accepted() {
    let output = cli()
        .args(["--plan", "max20"])
        .timeout(std::time::Duration::from_secs(5))
        .output()
        .expect("process should spawn");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("invalid value") || !stderr.contains("--plan"),
        "clap should accept 'max20' as a valid plan value, stderr: {stderr}"
    );
}

#[test]
fn plan_custom_is_accepted() {
    let output = cli()
        .args(["--plan", "custom"])
        .timeout(std::time::Duration::from_secs(5))
        .output()
        .expect("process should spawn");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("invalid value") || !stderr.contains("--plan"),
        "clap should accept 'custom' as a valid plan value, stderr: {stderr}"
    );
}

// ── Invalid arguments ───────────────────────────────────────────────────────

#[test]
fn invalid_plan_name_exits_nonzero_with_error() {
    cli()
        .args(["--plan", "enterprise"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value 'enterprise'"));
}

#[test]
fn invalid_view_mode_exits_nonzero_with_error() {
    cli()
        .args(["--view", "yearly"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value 'yearly'"));
}

#[test]
fn invalid_theme_exits_nonzero_with_error() {
    cli()
        .args(["--theme", "neon"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value 'neon'"));
}

#[test]
fn invalid_time_format_exits_nonzero_with_error() {
    cli()
        .args(["--time-format", "military"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value 'military'"));
}

#[test]
fn invalid_log_level_exits_nonzero_with_error() {
    cli()
        .args(["--log-level", "VERBOSE"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value 'VERBOSE'"));
}

#[test]
fn unknown_flag_exits_nonzero() {
    cli()
        .arg("--nonexistent-flag")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unexpected argument"));
}

#[test]
fn refresh_rate_out_of_range_exits_nonzero() {
    cli()
        .args(["--refresh-rate", "100"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("is not in"));
}

#[test]
fn refresh_rate_zero_exits_nonzero() {
    cli()
        .args(["--refresh-rate", "0"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("is not in"));
}

// ── Argument combinations ───────────────────────────────────────────────────

#[test]
fn help_with_other_flags_still_shows_help() {
    // --help takes precedence over other arguments in clap.
    cli()
        .args(["--plan", "pro", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Real-time token usage monitoring"));
}
