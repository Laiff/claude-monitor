# Contributing to claude-monitor

Thanks for your interest in contributing! Here's how to get started.

## Prerequisites

- Rust 1.75 or later — install via [rustup](https://rustup.rs)

## Getting Started

```bash
git clone https://github.com/Laiff/claude-monitor.git
cd claude-monitor
cargo build
```

### Running

```bash
cargo run -- --plan pro
```

### Testing

```bash
cargo test --workspace
```

## Project Structure

This is a Cargo workspace with five crates:

```
crates/
  monitor-core/      # Domain models, pricing, settings, calculations
  monitor-data/      # JSONL reading, session blocking, aggregation
  monitor-ui/        # TUI rendering (ratatui), views, themes
  monitor-runtime/   # Async orchestration, background refresh
  claude-monitor/    # CLI binary entrypoint
```

Dependencies flow downward: `claude-monitor` → `monitor-runtime` → `monitor-ui` → `monitor-data` → `monitor-core`.

## Pre-commit Checks

Run these before each commit to catch issues early:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To automate this with a git hook, create `.git/hooks/pre-commit`:

```bash
#!/bin/sh
set -e
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Then make it executable: `chmod +x .git/hooks/pre-commit`

## Pull Requests

1. Fork the repo and create a branch from `main`
2. Make your changes
3. Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` before submitting
4. Keep PRs focused — one feature or fix per PR
5. Write clear commit messages describing the "why"
6. CI must pass before merge — see `.github/workflows/ci.yml`

## Branch Protection (Maintainers)

Recommended settings for the `main` branch:

- **Require a pull request before merging** — at least 1 approval
- **Require status checks to pass** — require the `Check (ubuntu-latest)`, `Check (macos-latest)`, and `Cargo Deny` CI jobs
- **Require branches to be up to date before merging**
- **Do not allow bypassing the above settings**

## Reporting Issues

Open an issue on GitHub with:
- What you expected to happen
- What actually happened
- Steps to reproduce
- Your OS and Rust version (`rustc --version`)

## License

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
