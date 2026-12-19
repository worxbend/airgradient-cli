#!/usr/bin/env sh
set -eu
unset CDPATH

usage() {
	cat <<'USAGE'
Usage: install.sh [--version TAG] [--dir DIR]

Download an airgradient-cli release archive from GitHub Releases, verify its
sha256 checksum, and install the `airgradient-cli` binary into a directory on
PATH. If that directory is not already on PATH, add it to ~/.bashrc and
~/.zshrc.

Options:
  --version TAG   Install a specific release tag instead of the latest
                   (e.g. v0.1.0)
  --dir DIR       Install directory (default: $HOME/.local/bin)
  --help          Show this help text

Environment overrides:
  AIRGRADIENT_CLI_INSTALL_VERSION  Same as --version
  AIRGRADIENT_CLI_INSTALL_DIR      Same as --dir

Only Linux amd64/arm64 binaries are published; see docs/release-boundary.md
to build from source on other platforms.
USAGE
}

repo="worxbend/airgradient-cli"
bin_name="airgradient-cli"
version=${AIRGRADIENT_CLI_INSTALL_VERSION:-latest}
install_dir=${AIRGRADIENT_CLI_INSTALL_DIR:-}
install_dir_explicit=0

while [ "$#" -gt 0 ]; do
	case "$1" in
	--version)
		if [ "$#" -lt 2 ]; then
			echo "missing value for --version" >&2
			exit 2
		fi
		version=$2
		shift 2
		;;
	--dir)
		if [ "$#" -lt 2 ]; then
			echo "missing value for --dir" >&2
			exit 2
		fi
		install_dir=$2
		install_dir_explicit=1
		shift 2
		;;
	--help | -h)
		usage
		exit 0
		;;
	*)
		echo "unknown option: $1" >&2
		usage >&2
		exit 2
		;;
	esac
done

if [ "$install_dir_explicit" -eq 0 ] && [ -z "$install_dir" ]; then
	install_dir=${HOME:+${HOME}/.local/bin}
	if [ -z "$install_dir" ]; then
		echo "cannot determine default install directory: HOME is not set; pass --dir DIR or set AIRGRADIENT_CLI_INSTALL_DIR" >&2
		exit 2
	fi
fi

validate_version() {
	val=$1
	cleaned=$(printf '%sx' "$val" | LC_ALL=C tr -d '\001-\037\177')
	if [ -z "$val" ] || [ "$cleaned" != "${val}x" ]; then
		echo "invalid version: must not be empty or contain control characters" >&2
		exit 2
	fi
	case "$val" in
	*/* | *..*)
		echo "invalid version: $val" >&2
		exit 2
		;;
	esac
	if ! printf '%s\n' "$val" | grep -Eq '^v?[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9._-]+)?$'; then
		echo "invalid version: $val (expected semver tag like v0.6.0 or 0.6.0)" >&2
		exit 2
	fi
}

validate_install_dir() {
	dir=$1
	if [ -z "$dir" ]; then
		echo "invalid install directory: must not be empty" >&2
		exit 2
	fi
	cleaned=$(printf '%sx' "$dir" | LC_ALL=C tr -d '\001-\037\177')
	if [ "$cleaned" != "${dir}x" ]; then
		echo "invalid install directory: must not contain control characters or newlines" >&2
		exit 2
	fi
}

shell_single_quote() {
	printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

validate_install_dir "$install_dir"
if [ "$version" != "latest" ]; then
	validate_version "$version"
fi

os=$(uname -s)
case "$os" in
Linux) ;;
*)
	echo "airgradient-cli's install script only supports Linux (got $os)." >&2
	echo "Build from source with 'cargo install --path .'; see docs/release-boundary.md." >&2
	exit 1
	;;
esac

arch=$(uname -m)
case "$arch" in
x86_64 | amd64) arch_suffix=amd64 ;;
aarch64 | arm64) arch_suffix=arm64 ;;
*)
	echo "unsupported architecture: $arch (airgradient-cli publishes linux amd64/arm64 only)" >&2
	exit 1
	;;
esac

fetch() {
	url=$1
	out=$2
	if command -v curl >/dev/null 2>&1; then
		curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$out"
	elif command -v wget >/dev/null 2>&1; then
		wget --https-only --secure-protocol=TLSv1_2 -q "$url" -O "$out"
	else
		echo "curl or wget is required to install airgradient-cli" >&2
		exit 1
	fi
}

fetch_stdout() {
	url=$1
	if command -v curl >/dev/null 2>&1; then
		curl --proto '=https' --tlsv1.2 -fsSL "$url"
	elif command -v wget >/dev/null 2>&1; then
		wget --https-only --secure-protocol=TLSv1_2 -q "$url" -O -
	else
		echo "curl or wget is required to install airgradient-cli" >&2
		exit 1
	fi
}

# Release asset filenames embed the version (e.g.
# airgradient-cli-v0.1.0-linux-amd64.tar.gz), so "latest" must first be
# resolved to a concrete tag via the GitHub API before the asset URL can be
# built; unlike a version-independent filename, `.../latest/download/<name>`
# alone cannot work here.
if [ "$version" = "latest" ]; then
	echo "resolving latest release tag..." >&2
	api_response=$(fetch_stdout "https://api.github.com/repos/${repo}/releases/latest")
	version=$(printf '%s\n' "$api_response" | grep -Eo '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' | sed -nE '1s/^"tag_name"[[:space:]]*:[[:space:]]*"([^"]*)"$/\1/p')
	if [ -z "$version" ]; then
		echo "could not resolve the latest release tag from the GitHub API" >&2
		exit 1
	fi
	validate_version "$version"
fi

version_number=${version#v}
tag="v${version_number}"
asset="${bin_name}-${tag}-linux-${arch_suffix}.tar.gz"
base_url="https://github.com/${repo}/releases/download/${tag}"

verify_checksum() {
	dir=$1
	file=$2
	(
		cd -- "$dir"
		cr=$(printf '\r')
		matched_line=""
		match_count=0
		while IFS= read -r line || [ -n "$line" ]; do
			line=${line%"$cr"}
			case "$line" in
			*"  $file" | *" *$file" | *"  ./$file" | *" *./$file")
				hash=${line%%[[:space:]]*}
				if printf '%s\n' "$hash" | grep -Eq '^[0-9A-Fa-f]{64}$' &&
					{ [ "$line" = "$hash  $file" ] ||
						[ "$line" = "$hash *$file" ] ||
						[ "$line" = "$hash  ./$file" ] ||
						[ "$line" = "$hash *./$file" ]; }; then
					matched_line=$line
					match_count=$((match_count + 1))
				fi
				;;
			esac
		done <SHA256SUMS

		if [ "$match_count" -ne 1 ]; then
			echo "expected exactly one checksum entry for $file in SHA256SUMS (found $match_count)" >&2
			exit 1
		fi

		if command -v sha256sum >/dev/null 2>&1; then
			printf '%s\n' "$matched_line" | sha256sum -c -
		elif command -v shasum >/dev/null 2>&1; then
			printf '%s\n' "$matched_line" | shasum -a 256 -c -
		else
			echo "sha256sum or shasum is required to verify the download" >&2
			exit 1
		fi
	)
}

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/airgradient-cli-install.XXXXXX")
cleanup() {
	rm -rf -- "$tmp_dir"
}
trap cleanup EXIT HUP INT TERM

echo "downloading $asset ($tag)..." >&2
fetch "$base_url/$asset" "$tmp_dir/$asset"
fetch "$base_url/SHA256SUMS" "$tmp_dir/SHA256SUMS"

echo "verifying checksum..." >&2
verify_checksum "$tmp_dir" "$asset"

echo "extracting..." >&2
tar --no-same-owner --no-same-permissions -C "$tmp_dir" -xz -- "$bin_name" <"$tmp_dir/$asset"
if [ ! -f "$tmp_dir/$bin_name" ] || [ -L "$tmp_dir/$bin_name" ]; then
	echo "expected regular file $bin_name in $asset" >&2
	exit 1
fi

mkdir -p -- "$install_dir"
# Preserve any trailing newline from `pwd` via a sentinel so post-canonicalization
# validation catches control characters anywhere in the resolved path.
install_dir=$(cd -- "$install_dir" && pwd && printf x)
install_dir=${install_dir%x}
install_dir=${install_dir%?}
validate_install_dir "$install_dir"
install -m 0755 -- "$tmp_dir/$bin_name" "$install_dir/$bin_name"
printf 'installed %s to %s/%s\n' "$bin_name" "$install_dir" "$bin_name" >&2

quoted_install_dir=$(shell_single_quote "$install_dir")
path_export="export PATH=${quoted_install_dir}:\"\$PATH\""

rc_has_path_entry() {
	rc_file=$1
	[ -f "$rc_file" ] || return 1
	INSTALL_DIR=$install_dir PATH_EXPORT=$path_export awk '
		function strip_comment(s,    i, ch, in_sq, in_dq, prev) {
			in_sq = 0
			in_dq = 0
			prev = ""
			for (i = 1; i <= length(s); i++) {
				ch = substr(s, i, 1)
				if (in_sq) {
					if (ch == "\047") in_sq = 0
				} else if (in_dq) {
					if (ch == "\\" && i < length(s)) {
						i++
						prev = substr(s, i, 1)
						continue
					}
					if (ch == "\"") in_dq = 0
				} else {
					if (ch == "\047") {
						in_sq = 1
					} else if (ch == "\"") {
						in_dq = 1
					} else if (ch == "\\" && i < length(s)) {
						i++
						prev = substr(s, i, 1)
						continue
					} else if (ch == "#" && (i == 1 || prev ~ /[[:space:]]/)) {
						return substr(s, 1, i - 1)
					}
				}
				prev = ch
			}
			return s
		}
		BEGIN {
			dir = ENVIRON["INSTALL_DIR"]
			exact = ENVIRON["PATH_EXPORT"]
			dir_len = length(dir)
			found = 0
		}
		{
			line = $0
			sub(/\r$/, "", line)
			code = strip_comment(line)
			sub(/^[[:space:]]+/, "", code)
			sub(/[[:space:]]+$/, "", code)
			if (code == "") {
				next
			}
			if (code == exact) {
				found = 1
				exit 0
			}
			if (!match(code, /(^|[[:space:];&|])PATH=/)) {
				next
			}
			rest = substr(code, RSTART + RLENGTH)
			pos = 1
			while (pos <= length(rest)) {
				rel = index(substr(rest, pos), dir)
				if (rel == 0) {
					break
				}
				idx = pos + rel - 1
				before = (idx == 1) ? "=" : substr(rest, idx - 1, 1)
				after_pos = idx + dir_len
				after = (after_pos > length(rest)) ? "" : substr(rest, after_pos, 1)
				if ((before == "=" || before == ":" || before == "\047" || before == "\"" || before ~ /[[:space:]]/) &&
					(after == "" || after == ":" || after == "\047" || after == "\"" || after ~ /[[:space:]]/)) {
					found = 1
					exit 0
				}
				pos = idx + 1
			}
		}
		END {
			exit(found ? 0 : 1)
		}
	' "$rc_file"
}

add_path_line() {
	rc_file=$1
	if rc_has_path_entry "$rc_file"; then
		return 1
	fi
	{
		printf '\n'
		printf '# added by airgradient-cli'\''s install.sh\n'
		printf '%s\n' "$path_export"
	} >>"$rc_file"
	printf 'added %s to PATH in %s\n' "$install_dir" "$rc_file" >&2
	return 0
}

case "$install_dir" in
*:*)
	printf 'warning: install directory %s contains ":"; POSIX PATH cannot represent directories containing ":", so shell rc updates were skipped. Invoke %s/%s directly or install to a directory without ":".\n' "$install_dir" "$install_dir" "$bin_name" >&2
	;;
*)
	case ":${PATH:-}:" in
	*":$install_dir:"*) ;;
	*)
		if [ -n "${HOME:-}" ]; then
			rc_updated=0
			if add_path_line "${HOME}/.bashrc"; then
				rc_updated=1
			fi
			if add_path_line "${HOME}/.zshrc"; then
				rc_updated=1
			fi
			if [ "$rc_updated" -eq 1 ]; then
				printf 'PATH updated; restart your shell (or run: %s) to use %s\n' "$path_export" "$bin_name" >&2
			fi
		else
			printf 'HOME is not set; skipped shell rc updates. Add %s to PATH (or run: %s) to use %s\n' "$install_dir" "$path_export" "$bin_name" >&2
		fi
		;;
	esac
	;;
esac

"$install_dir/$bin_name" --help >/dev/null
echo "$bin_name installed successfully; run '$bin_name --help' to get started" >&2
