#!/usr/bin/env bash
# Builds Linux/Windows releases while stripping local filesystem prefixes from Rust source locations.
# Execute from a Rust environment that already has the desired targets and build dependencies.
set -euo pipefail
cd "$(dirname "$0")/.."
project="$(pwd -P)"
tool_cargo="${CARGO_HOME:-$HOME/.cargo}"
tool_rustup="${RUSTUP_HOME:-$HOME/.rustup}"
mode="${1:-linux}"
if [[ "$mode" != linux && "$mode" != windows ]]; then
  echo "Usage: $0 [linux|windows]" >&2
  exit 2
fi
# Cargo handles flags encoded with the unit separator, including paths with spaces.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${project}=/src/okno"$'\x1f'"--remap-path-prefix=${tool_cargo}=/rust/cargo"$'\x1f'"--remap-path-prefix=${tool_rustup}=/rust/toolchain"
args=(--locked --release --jobs 3 --bin okno-assistant --bin okno-fixture)
if [[ -n "${SKYFADE_FEATURES:-}" ]]; then args+=(--no-default-features --features "$SKYFADE_FEATURES"); fi
if [[ "$mode" == windows ]]; then
  args+=(--target x86_64-pc-windows-gnu)
fi
cargo build "${args[@]}"
