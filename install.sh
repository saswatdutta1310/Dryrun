#!/bin/sh
set -eu

REPO="${DRYRUN_REPO:-saswatdutta1310/Dryrun}"
INSTALL_DIR="${DRYRUN_INSTALL_DIR:-$HOME/.local/bin}"

fail() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

need_cmd() {
    if ! command -v "$1" >/dev/null 2>&1; then
        fail "required command '$1' was not found in PATH"
    fi
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux) os_part="unknown-linux-gnu" ;;
        Darwin) os_part="apple-darwin" ;;
        *) fail "unsupported operating system '$os' (expected Linux or Darwin)" ;;
    esac

    case "$arch" in
        x86_64|amd64) arch_part="x86_64" ;;
        arm64|aarch64)
            if [ "$os" = "Darwin" ]; then
                arch_part="aarch64"
            else
                fail "unsupported Linux architecture '$arch' (pre-built Linux binaries are x86_64)"
            fi
            ;;
        *) fail "unsupported CPU architecture '$arch'" ;;
    esac

    printf '%s-%s\n' "$arch_part" "$os_part"
}

fetch_to_file() {
    url="$1"
    dest="$2"
    tmp_dest="${dest}.part"
    rm -f "$tmp_dest"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 2 --connect-timeout 15 -o "$tmp_dest" "$url" \
            || fail "failed to download '$url'"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$tmp_dest" "$url" \
            || fail "failed to download '$url'"
    else
        fail "either 'curl' or 'wget' is required to download releases"
    fi
    mv -f "$tmp_dest" "$dest"
}

fetch_latest_tag() {
    api_url="https://api.github.com/repos/$REPO/releases/latest"
    json_file="$TMPDIR_WORK/release.json"
    fetch_to_file "$api_url" "$json_file"
    tag="$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$json_file" | head -n 1)"
    if [ -z "$tag" ]; then
        fail "could not determine latest published release tag from $api_url"
    fi
    printf '%s\n' "$tag"
}

compute_sha256() {
    file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}'
    else
        fail "neither 'sha256sum' nor 'shasum' is available to verify checksums"
    fi
}

main() {
    need_cmd tar
    need_cmd uname
    need_cmd mktemp

    target="$(detect_target)"
    TMPDIR_WORK="$(mktemp -d)"
    trap 'rm -rf "$TMPDIR_WORK"' EXIT INT TERM

    if [ -n "${DRYRUN_VERSION:-}" ]; then
        tag="$DRYRUN_VERSION"
    else
        tag="$(fetch_latest_tag)"
    fi

    archive_name="dryrun-${tag}-${target}.tar.gz"
    base_url="https://github.com/$REPO/releases/download/$tag"

    archive_path="$TMPDIR_WORK/$archive_name"
    sums_path="$TMPDIR_WORK/SHA256SUMS.txt"

    printf 'Downloading %s (%s)...\n' "$archive_name" "$tag"
    fetch_to_file "$base_url/$archive_name" "$archive_path"
    fetch_to_file "$base_url/SHA256SUMS.txt" "$sums_path"

    expected_sha="$(awk -v name="$archive_name" '$2 == name || $2 == ("*" name) { print $1; exit }' "$sums_path")"
    if [ -z "$expected_sha" ]; then
        fail "checksum entry for '$archive_name' not found in SHA256SUMS.txt"
    fi

    actual_sha="$(compute_sha256 "$archive_path")"
    if [ "$actual_sha" != "$expected_sha" ]; then
        fail "checksum mismatch for '$archive_name' (expected $expected_sha, got $actual_sha)"
    fi
    printf 'Verified SHA-256 checksum.\n'

    extract_dir="$TMPDIR_WORK/extract"
    mkdir -p "$extract_dir"
    tar -xzf "$archive_path" -C "$extract_dir"

    pkg_dir="$extract_dir/dryrun-${tag}-${target}"
    for bin in dryrun dryrun-mcp; do
        if [ ! -s "$pkg_dir/$bin" ]; then
            fail "expected binary '$bin' missing or empty in archive"
        fi
    done

    mkdir -p "$INSTALL_DIR"
    for bin in dryrun dryrun-mcp; do
        staged="$INSTALL_DIR/.${bin}.tmp.$$"
        cp "$pkg_dir/$bin" "$staged"
        chmod 0755 "$staged"
        mv -f "$staged" "$INSTALL_DIR/$bin"
    done

    printf 'Installed dryrun and dryrun-mcp to %s\n' "$INSTALL_DIR"

    case ":${PATH:-}:" in
        *":$INSTALL_DIR:"*)
            printf 'PATH already includes %s.\n' "$INSTALL_DIR"
            ;;
        *)
            printf '\nAdd %s to your PATH by adding this line to your shell profile (~/.zshrc or ~/.bashrc):\n' "$INSTALL_DIR"
            printf '  export PATH="%s:$PATH"\n' "$INSTALL_DIR"
            ;;
    esac

    printf '\nTo uninstall later:\n'
    printf '  rm -f "%s/dryrun" "%s/dryrun-mcp"\n' "$INSTALL_DIR" "$INSTALL_DIR"
}

main "$@"
