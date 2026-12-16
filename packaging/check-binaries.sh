#!/usr/bin/env bash
# Record platform, dynamic requirements, and digest without launching binaries.
set -euo pipefail
cd "$(dirname "$0")/.."
for f in target/release/okno-assistant target/release/okno-fixture target/x86_64-pc-windows-gnu/release/{okno-assistant,okno-fixture}.exe; do
  [ -f "$f" ] || continue
  file "$f"
  stat -c '%s bytes' "$f"
  sha256sum "$f"
  if [[ "$f" == *.exe ]]; then
    objdump -p "$f" | grep -E '^Subsystem[[:space:]]|DLL Name:'
  else
    readelf -dW "$f" | grep -E 'NEEDED|RUNPATH|RPATH'
    printf 'Max mandatory GLIBC symbol version: '
    readelf -VW "$f" | grep 'Flags: none' | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' | sort -Vu | tail -1
  fi
  printf '\n'
done
