# Testing Conventions

## Overview

claude-monitor has **420+ tests** across 5 crates with **84% line coverage** (as of 2026-03-30).

| Crate | Unit Tests | Integration Tests | Doc-tests |
|-------|-----------|-------------------|-----------|
| monitor-core | 217 | — | 6 |
| monitor-ui | 89 | — | 1 |
| monitor-data | 58 | 7 | 2 |
| monitor-runtime | 34 | — | 1 |
| claude-monitor | 5 | — | — |

## Test Structure

All tests use **inline `#[cfg(test)]` modules** at the bottom of each source file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_something() {
        // ...
    }
}
```

Integration tests live in `crates/<crate>/tests/`. Currently only `monitor-data` has an integration test file (`pipeline_integration.rs`).

## Test Helpers

- **`make_entry()`** — factory function for creating `UsageEntry` test data. Found in modules that test the data pipeline (analyzer, aggregator, reader).
- **`tempfile::TempDir`** — used for all filesystem tests. Never manipulate `$HOME` or real directories.
- **Test fixture files** — `tests/fixtures/sample_usage.jsonl` and `tests/fixtures/sample_with_limits.jsonl` provide realistic JSONL data for integration tests.

## Running Tests

```bash
cargo test --workspace               # All tests (unit + integration + doc-tests)
cargo test -p monitor-core           # Single crate
cargo test test_name --workspace     # Single test by name
cargo test --workspace -- --nocapture # With stdout
```

## Coverage

Coverage is measured with [cargo-tarpaulin](https://github.com/xd009642/tarpaulin):

```bash
cargo tarpaulin --workspace          # Print summary
cargo tarpaulin --workspace --out html --output-dir coverage/  # HTML report
```

CI uploads coverage to Codecov on every push to `main` and on PRs.

### Coverage Baseline (2026-03-30)

**Overall: 84.14% (1873/2226 lines)**

High coverage (>95%): `formatting`, `p90`, `analysis`, `table_view`, `header`, `session_view`, `indicators`, `progress_bar`

Moderate coverage (80-95%): `calculations`, `data_processors`, `models`, `pricing`, `plans`, `aggregator`, `analyzer`, `reader`, `themes`, `data_manager`, `session_monitor`, `notifications`, `settings`

Low coverage (<80%): `orchestrator` (69%), `app` (33%), `bootstrap` (23%), `main` (0%)

The low-coverage files are primarily TUI event loops and process bootstrap code that require terminal/async infrastructure to test.

## Benchmarks

Benchmarks use Cargo's built-in benchmark harness and live in `crates/monitor-core/benches/`:

```bash
cargo bench -p monitor-core          # Run all benchmarks
cargo bench -p monitor-core -- pricing  # Filter by name
```

## Writing New Tests

1. Place unit tests in an inline `#[cfg(test)]` module in the same file.
2. Use `tempfile::TempDir` for any filesystem operations — never touch real directories.
3. Build test data with existing helpers (`make_entry()`) or create similar factories.
4. For async code, use `#[tokio::test]`.
5. Return `Result<T>` from `monitor_core::error` in fallible test helpers.
