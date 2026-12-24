#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

if ! command -v cargo >/dev/null 2>&1; then
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
    fi
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "Rust toolchain not found, installing with rustup..."
    if ! command -v curl >/dev/null 2>&1; then
        echo "error: curl is required to install rustup" >&2
        exit 1
    fi
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi

TARGET_DIR="${CARGO_TARGET_DIR:-target}"
cargo build --release

install_dir="$HOME/.local/bin"
mkdir -p "$install_dir"
install -m 0755 "$TARGET_DIR/release/peekapic" "$install_dir/peekapic"
if command -v strip >/dev/null 2>&1; then
    strip --strip-unneeded "$install_dir/peekapic"
fi
echo "Installed peekapic to $install_dir/peekapic"
