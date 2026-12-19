//! Offline integration tests for `scripts/release-dry-run.sh`.
//!
//! Exercises local release archive staging, SHA-256 manifest verification,
//! CLI argument validation, output-directory guards, and `CDPATH` safety
//! without compiling the release binary or touching the repository's `dist/`.
//! Preserves the `--test release_dry_run` Cargo integration-test target name.

mod helpers;
mod staging_and_checksums;
mod validation_and_paths;
