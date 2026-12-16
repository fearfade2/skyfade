#!/usr/bin/env bash
# Package checked builds; does NOT install anything or download dependencies.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 022
mkdir -p dist
v="$(awk -F\" '/^version = /{print $2; exit}' Cargo.toml)"
test -n "$v"
p="$(mktemp -d -- "$PWD/dist/.okno-package.XXXXXXXX")"
trap 'rm -rf -- "$p"' EXIT
base="skyfade-$v"
linux="${SKYFADE_LINUX_DIR:-target/release}"
windows="${SKYFADE_WINDOWS_DIR:-target/x86_64-pc-windows-gnu/release}"
mkdir -p "$p/$base-linux" "$p/$base-windows" "$p/$base-source"
detar() {
  tar --sort=name --mtime=@1767225600 --owner=0 --group=0 --numeric-owner -C "$p" -cf - "$1" | gzip -n -9 > "$2"
}
copy_docs() {
  install -m644 README.md PROVENANCE.md "$1"
  [ ! -f THIRD-PARTY-NOTICES.txt ] || install -m644 THIRD-PARTY-NOTICES.txt "$1"
  [ ! -d THIRD-PARTY ] || cp -r THIRD-PARTY "$1"
  if test -f src/ui/fonts/OFL.txt; then
    install -m644 src/ui/fonts/OFL.txt "$1/Inter-OFL.txt"
    test ! -f src/ui/fonts/NOTICE.txt || install -m644 src/ui/fonts/NOTICE.txt "$1/Inter-NOTICE.txt"
  fi
  cp -r docs "$1"
}
if [ -x "$linux/okno-assistant" ]; then
  d="$p/$base-linux"
  copy_docs "$d"
  install -m755 "$linux/okno-assistant" "$d/skyfade"
  [ ! -x "$linux/okno-fixture" ] || install -m755 "$linux/okno-fixture" "$d"
  install -m644 packaging/okno.svg "$d/skyfade.svg"
  install -m644 packaging/okno.png "$d/skyfade.png"
  install -m644 packaging/okno.desktop "$d/skyfade.desktop.example"
  install -m644 packaging/LINUX-START.txt "$d"/
  detar "$base-linux" "dist/$base-linux-x86_64.tar.gz"
fi
if [ -f "$windows/okno-assistant.exe" ]; then
  d="$p/$base-windows"
  copy_docs "$d"
  install -m755 "$windows/okno-assistant.exe" "$d/skyfade.exe"
  install -m644 packaging/WINDOWS-START.txt "$d"/
  [ ! -f "$windows/okno-fixture.exe" ] || install -m755 "$windows/okno-fixture.exe" "$d"
  python3 packaging/zip.py "dist/$base-windows-x86_64.zip" "$d"
fi
d="$p/$base-source"
copy_docs "$d"
install -m644 Cargo.toml Cargo.lock build.rs "$d"
cp -r src tests qa packaging "$d"
[ ! -d examples ] || cp -r examples "$d"/
find "$d" -type d -name __pycache__ -prune -exec rm -rf {} +
find "$d" -type f \( -name '*.log' -o -name '*.pyc' \) -delete
detar "$base-source" "dist/$base-source.tar.gz"
( cd dist; sha256sum -- "$base"-*.tar.gz $([ -f "$base-windows-x86_64.zip" ] && printf '%s' "$base-windows-x86_64.zip" || true) > "$base-SHA256.txt" )
