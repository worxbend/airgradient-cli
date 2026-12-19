#!/usr/bin/env bash

set -euo pipefail
unset CDPATH

DEFAULT_TARGET="x86_64-unknown-linux-gnu"
SUPPORTED_TARGETS=(
  "x86_64-unknown-linux-gnu"
  "aarch64-unknown-linux-gnu"
)
TARGET="$DEFAULT_TARGET"
OUTPUT_DIR="dist"
OUTPUT_DIR_EXPLICIT=false
BIN_NAME="airgradient-cli"
SKIP_BUILD=false
BINARY_OVERRIDE=""

usage() {
  cat <<'USAGE'
Usage: scripts/release-dry-run.sh [--target <triple>] [--output-dir <dir>] [--skip-build --binary <path>]

Builds and stages a Linux release artifact locally.
This is a dry run only: it does not tag, publish, upload, sign, or generate shell completions.
USAGE
}

fail() {
  printf 'release dry run failed: %s\n' "$1" >&2
  exit 1
}

resolve_path_from() {
  local base="$1"
  local path="$2"
  if [[ "$path" == /* ]]; then
    printf '%s\n' "$path"
  else
    printf '%s/%s\n' "${base%/}" "$path"
  fi
}

while (($# > 0)); do
  case "$1" in
    --target)
      (($# >= 2)) || fail "unsupported invocation: --target requires a value"
      TARGET="$2"
      shift 2
      ;;
    --output-dir)
      (($# >= 2)) || fail "unsupported invocation: --output-dir requires a value"
      OUTPUT_DIR="$2"
      OUTPUT_DIR_EXPLICIT=true
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=true
      shift
      ;;
    --binary)
      (($# >= 2)) || fail "unsupported invocation: --binary requires a value"
      BINARY_OVERRIDE="$2"
      shift 2
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      fail "unsupported invocation: unexpected argument '$1'"
      ;;
  esac
done

[[ -n "$TARGET" ]] || fail "unsupported invocation: --target must not be empty"
[[ -n "$OUTPUT_DIR" ]] || fail "unsupported invocation: --output-dir must not be empty"
TARGET_SUPPORTED=false
for supported_target in "${SUPPORTED_TARGETS[@]}"; do
  if [[ "$TARGET" == "$supported_target" ]]; then
    TARGET_SUPPORTED=true
    break
  fi
done
if [[ "$TARGET_SUPPORTED" != true ]]; then
  fail "unsupported target '$TARGET': release dry run supports only ${SUPPORTED_TARGETS[*]}"
fi
if [[ "$SKIP_BUILD" == false && -n "$BINARY_OVERRIDE" ]]; then
  fail "unsupported invocation: --binary requires --skip-build"
fi
if [[ "$SKIP_BUILD" == true && -z "$BINARY_OVERRIDE" ]]; then
  fail "unsupported invocation: --skip-build requires --binary <path>"
fi

CALLER_PWD="${PWD:-$(pwd)}"
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

if [[ "$OUTPUT_DIR_EXPLICIT" == true ]]; then
  OUTPUT_DIR_PATH="$(resolve_path_from "$CALLER_PWD" "$OUTPUT_DIR")"
else
  OUTPUT_DIR_PATH="$REPO_ROOT/$OUTPUT_DIR"
fi

if [[ -n "$BINARY_OVERRIDE" ]]; then
  BINARY_OVERRIDE_PATH="$(resolve_path_from "$CALLER_PWD" "$BINARY_OVERRIDE")"
else
  BINARY_OVERRIDE_PATH=""
fi

cd -- "$REPO_ROOT"

[[ -f "LICENSE" ]] || fail "missing checked-in LICENSE at $REPO_ROOT/LICENSE"
[[ -f "Cargo.toml" ]] || fail "missing Cargo.toml at $REPO_ROOT/Cargo.toml"

find_dir="$OUTPUT_DIR_PATH"
if [[ "$find_dir" != /* ]]; then
  find_dir="./$find_dir"
fi
if [[ ( -e "$find_dir" || -L "$find_dir" ) && ! -d "$find_dir" ]]; then
  fail "output path exists but is not a directory: $OUTPUT_DIR"
fi
if [[ -d "$find_dir" && -n "$(find -H "$find_dir" -mindepth 1 -print -quit)" ]]; then
  fail "output directory must be absent or empty before release dry run: $OUTPUT_DIR"
fi

VERSION="$(
  awk -F '=' '
    /^\[package\][[:space:]]*$/ { in_package = 1; next }
    /^\[/ { if (in_package) exit }
    in_package && $1 ~ /^[[:space:]]*version[[:space:]]*$/ {
      value = $2
      sub(/#.*/, "", value)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", value)
      gsub(/^"|"$/, "", value)
      print value
      exit
    }
  ' Cargo.toml
)"
[[ -n "$VERSION" ]] || fail "missing package version in Cargo.toml"

if command -v sha256sum >/dev/null 2>&1; then
  CHECKSUM_CMD=(sha256sum)
elif command -v shasum >/dev/null 2>&1; then
  CHECKSUM_CMD=(shasum -a 256)
else
  fail "missing checksum tool: install sha256sum or shasum"
fi

if [[ "$SKIP_BUILD" == true ]]; then
  BINARY_PATH="$BINARY_OVERRIDE_PATH"
  [[ -f "$BINARY_PATH" ]] || fail "missing binary for --skip-build: $BINARY_OVERRIDE"
  [[ -x "$BINARY_PATH" ]] || fail "binary for --skip-build is not executable: $BINARY_OVERRIDE"
else
  cargo build --locked --release --target "$TARGET"
  BINARY_PATH="target/$TARGET/release/$BIN_NAME"
  [[ -f "$BINARY_PATH" ]] || fail "missing built binary after build: $BINARY_PATH"
fi

ARTIFACT_NAME="$BIN_NAME-v$VERSION-$TARGET.tar.gz"
STAGING_DIR="$(mktemp -d)"

cleanup() {
  rm -rf -- "$STAGING_DIR"
}
trap cleanup EXIT HUP INT TERM

PAYLOAD_DIR="$STAGING_DIR/payload"
mkdir -p -- "$PAYLOAD_DIR"
cp -- "$BINARY_PATH" "$PAYLOAD_DIR/$BIN_NAME"
cp -- "LICENSE" "$PAYLOAD_DIR/LICENSE"

STAGED_ARTIFACT="$STAGING_DIR/$ARTIFACT_NAME"
STAGED_CHECKSUMS="$STAGING_DIR/SHA256SUMS"

tar -C "$PAYLOAD_DIR" -cz -- "$BIN_NAME" "LICENSE" >"$STAGED_ARTIFACT"

(
  cd -- "$STAGING_DIR"
  "${CHECKSUM_CMD[@]}" "$ARTIFACT_NAME" >"$STAGED_CHECKSUMS"
)

mkdir -p -- "$OUTPUT_DIR_PATH"
OUTPUT_DIR_ABS="$(cd -- "$OUTPUT_DIR_PATH" && pwd)"
ARTIFACT_PATH="$OUTPUT_DIR_ABS/$ARTIFACT_NAME"
CHECKSUMS_PATH="$OUTPUT_DIR_ABS/SHA256SUMS"

mv -- "$STAGED_ARTIFACT" "$ARTIFACT_PATH"
mv -- "$STAGED_CHECKSUMS" "$CHECKSUMS_PATH"

printf 'Staged release dry run artifact: %s\n' "$ARTIFACT_PATH"
printf 'Staged release dry run checksums: %s\n' "$CHECKSUMS_PATH"
