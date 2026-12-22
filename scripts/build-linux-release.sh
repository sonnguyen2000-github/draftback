#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ "$(uname -s)" != "Linux" ]]; then
    echo "error: build-linux-release.sh must run on Linux (use a Linux VM or container)." >&2
    exit 1
fi

for tool in cargo cargo-deb dpkg-deb; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' was not found; install Rust/Cargo, cargo-deb, and dpkg." >&2
        exit 1
    fi
done

VERSION="${1:-${VERSION:-}}"
ARCH="${2:-${ARCH:-}}"
TARGET="${3:-${TARGET:-}}"

if [[ -z "$VERSION" ]]; then
    VERSION="$(awk -F '"' '/^version = "/ { print $2; exit }' "$ROOT_DIR/Cargo.toml")"
fi
if [[ -z "$VERSION" || ! "$VERSION" =~ ^[0-9][A-Za-z0-9.+~:-]*$ ]]; then
    echo "error: invalid version '$VERSION'; pass a Debian-compatible version (for example 0.1.0)." >&2
    exit 1
fi

host_arch="$(uname -m)"
if [[ -z "$ARCH" ]]; then
    case "$TARGET" in
        x86_64-unknown-linux-gnu) ARCH=amd64 ;;
        aarch64-unknown-linux-gnu) ARCH=arm64 ;;
        *)
            case "$host_arch" in
                x86_64) ARCH=amd64 ;;
                aarch64|arm64) ARCH=arm64 ;;
                *)
                    echo "error: unsupported host architecture '$host_arch'; use amd64 or arm64." >&2
                    exit 1
                    ;;
            esac
            ;;
    esac
fi

case "$ARCH" in
    amd64)
        expected_target=x86_64-unknown-linux-gnu
        ;;
    arm64)
        expected_target=aarch64-unknown-linux-gnu
        ;;
    *)
        echo "error: unsupported architecture '$ARCH'; choose amd64 or arm64." >&2
        exit 1
        ;;
esac

if [[ -n "$TARGET" && "$TARGET" != "$expected_target" ]]; then
    echo "error: architecture '$ARCH' requires target '$expected_target', not '$TARGET'." >&2
    exit 1
fi
if [[ -z "$TARGET" && "$host_arch" != "x86_64" && "$ARCH" == amd64 ]] ||
   [[ -z "$TARGET" && "$host_arch" != "aarch64" && "$host_arch" != "arm64" && "$ARCH" == arm64 ]]; then
    echo "error: '$ARCH' must be built natively on a matching Linux runner or with TARGET='$expected_target'." >&2
    exit 1
fi

DIST_DIR="$ROOT_DIR/dist"
mkdir -p "$DIST_DIR"
BUILD_ARGS=(--release -p draftback-cli -p draftback-linux-daemon -p draftback-linux-tray -p draftback-linux-ui)
DEB_ARGS=(deb -p draftback-linux-package --no-build --deb-version "$VERSION-1" --output)
if [[ -n "$TARGET" ]]; then
    BUILD_ARGS+=(--target "$TARGET")
    DEB_ARGS+=(--target "$TARGET")
fi

echo "==> Building Linux release binaries ($ARCH${TARGET:+, $TARGET})..."
cargo build "${BUILD_ARGS[@]}"

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/draftback-deb.XXXXXX")"
trap 'rm -rf "$tmp_dir"' EXIT

echo "==> Packaging draftback_${VERSION}-1_${ARCH}.deb..."
cargo "${DEB_ARGS[@]}" "$tmp_dir"

matches=("$tmp_dir"/draftback_"$VERSION"-1_*.deb)
if [[ ! -f "${matches[0]}" || "${#matches[@]}" -ne 1 ]]; then
    echo "error: cargo-deb did not produce exactly one draftback_${VERSION}-1 package in $tmp_dir." >&2
    exit 1
fi

actual_arch="$(dpkg-deb --field "${matches[0]}" Architecture)"
if [[ "$actual_arch" != "$ARCH" ]]; then
    echo "error: cargo-deb produced architecture '$actual_arch', expected '$ARCH'." >&2
    exit 1
fi

deb_path="$DIST_DIR/draftback_${VERSION}-1_${ARCH}.deb"
mv "${matches[0]}" "$deb_path"

sum_files=("$DIST_DIR"/draftback_"$VERSION"-1_*.deb)
(
    cd "$DIST_DIR"
    sha256sum "${sum_files[@]##*/}" > SHA256SUMS
)

echo "==> Done:"
ls -lh "$deb_path" "$DIST_DIR/SHA256SUMS"
