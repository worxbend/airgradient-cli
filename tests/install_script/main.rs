//! Offline integration tests for `scripts/install.sh`.
//!
//! Exercises the shipped POSIX `sh` release installer against a temp `HOME`,
//! fixture `.tar.gz` archives and `SHA256SUMS` manifests, and local `curl` /
//! `wget` stubs — never touching the network or the host user's shell rc files.
//! Organized by contract surface while preserving the `--test install_script`
//! Cargo integration-test target name.

#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

mod checksum_and_archive;
mod harness;
mod install_and_path;
