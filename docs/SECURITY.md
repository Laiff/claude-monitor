# Security Practices

Security conventions and policies for the claude-monitor project.

## Dependency Management

### Automated Auditing

Two tools run in CI on every push and PR:

- **cargo-deny** (`deny.toml`) — checks licenses, advisories, duplicate deps, and source verification
- **cargo-audit** (`rustsec/audit-check`) — scans for known vulnerabilities in the RustSec advisory database

### Dependabot

Dependabot is configured for both `github-actions` and `cargo` ecosystems with weekly checks. Cargo PRs are auto-labeled `dependencies` and `rust`.

### License Policy

Only these licenses are permitted for dependencies:

- MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC
- Unicode-3.0, Unicode-DFS-2016, Zlib, MPL-2.0

New dependencies with other licenses will fail the `cargo deny check` CI step. To add a new allowed license, update the `[licenses].allow` list in `deny.toml`.

### Source Policy

All dependencies must come from crates.io. Unknown registries and direct git dependencies are denied. To add an exception, update the `[sources]` section in `deny.toml`.

## Adding Dependencies

Before adding a new dependency:

1. Verify its license is in the allow list (see `deny.toml`)
2. Check for known advisories: `cargo audit`
3. Prefer workspace-managed versions in `[workspace.dependencies]`
4. Run `cargo deny check` locally to validate

## Running Security Checks Locally

```bash
# Full cargo-deny check (licenses, advisories, bans, sources)
cargo deny check

# Vulnerability scan only
cargo audit

# Update advisory database
cargo audit --update
```

## Supply Chain Hardening

- **Release profile**: LTO, symbol stripping, and single codegen unit enabled (`[profile.release]` in root `Cargo.toml`)
- **Workspace-managed deps**: All dependency versions are centralized in `[workspace.dependencies]` to prevent version drift
- **Lockfile committed**: `Cargo.lock` is checked in for reproducible builds
- **No git dependencies**: All deps sourced from crates.io registry only

## Reporting Vulnerabilities

If you discover a security vulnerability, please report it responsibly by opening a private security advisory on the GitHub repository rather than a public issue.
