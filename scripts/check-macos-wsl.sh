#!/usr/bin/env bash
# Ubuntu WSL2 で macOS（Apple Silicon）向けに check と clippy を行う。
# リンク（macOS SDK が要る）と実行（テスト・起動）はできないので、GitHub Actions の「macOS CI」で確かめる。
set -euo pipefail

repo=$(cd -- "$(dirname -- "$0")/.." && pwd)
cd -- "$repo"
target=aarch64-apple-darwin
target_dir="${CARGO_TARGET_DIR:-$HOME/vz-target-mac}"

if ! command -v cargo-zigbuild >/dev/null; then
    printf 'cargo-zigbuild がありません。uv tool install cargo-zigbuild で入れてください\n' >&2
    exit 1
fi
if ! command -v zig >/dev/null && [[ -z ${CARGO_ZIGBUILD_ZIG_PATH:-} ]]; then
    # uv tool install cargo-zigbuild が入れた ziglang の zig を使う。
    zig_bin=$(find "$HOME/.local/share/uv/tools/cargo-zigbuild" -path '*/ziglang/zig' -type f -print -quit 2>/dev/null || true)
    if [[ -z $zig_bin ]]; then
        printf 'zig がありません\n' >&2
        exit 1
    fi
    export CARGO_ZIGBUILD_ZIG_PATH=$zig_bin
fi
if ! command -v rustup >/dev/null; then
    printf 'rustup がありません（~/.cargo/bin を PATH に入れてください）\n' >&2
    exit 1
fi
installed=$(rustup target list --installed)
if ! grep -qx "$target" <<<"$installed"; then
    rustup target add "$target"
fi

# Objective-C のヘッダーは zig が持っているので、型チェックに SDK は要らない。
cargo-zigbuild check --locked --all-targets --target "$target" --target-dir "$target_dir"
cargo-zigbuild clippy --locked --all-targets --target "$target" --target-dir "$target_dir"
printf 'macOS 向けの check と clippy が完了しました\n'
