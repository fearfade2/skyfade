#!/bin/bash
# Run against our own disposable Xvfb server, never the existing desktop.
# Usage: bash qa/run-x11.sh [target/release] [new-report-directory] [--soak|--providers]
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
bin=$(cd -- "${1:-$here/../target/release}" && pwd -P)
out=${2:-}
scope=${3:-}
if [[ -n "$scope" && "$scope" != --soak && "$scope" != --providers ]] || (( $# > 3 )); then
    echo "Usage: bash qa/run-x11.sh [bin-directory] [new-report-directory] [--soak|--providers]" >&2
    exit 2
fi
for exe in Xvfb xauth mcookie xdotool xdpyinfo xprop xfwm4 dbus-run-session gdbus python3; do
    command -v "$exe" >/dev/null || { echo "Missing QA dependency: $exe" >&2; exit 2; }
done
app=skyfade
[[ -f "$bin/$app" ]] || app=okno-assistant
for exe in "$app" okno-fixture; do
    [[ -x "$bin/$exe" ]] || { echo "Build $exe first (cargo build --locked --release)." >&2; exit 2; }
done
python3 -I -c 'from PIL import Image'
if [[ -z "$out" ]]; then
    out=$(mktemp -d -- /tmp/okno-report.XXXXXXXX)
else
    mkdir -- "$out"
    out=$(cd -- "$out" && pwd -P)
fi
echo "QA report: $out"
home=$(mktemp -d -- /tmp/okno-display.XXXXXXXX)
xvfb=
cleanup() {
    if [[ -n "$xvfb" ]]; then
        kill "$xvfb" 2>/dev/null || :
        wait "$xvfb" || :
    fi
    python3 -I -c 'import shutil,sys;shutil.rmtree(sys.argv[1])' "$home"
}
trap cleanup EXIT
touch "$home/auth"
cd -- "$home"
number=$((1000 + RANDOM % 20000))
display=:$number
# No inherited display, D-Bus, input method, audio, browser, API keys, recorder,
# local model or editor session. No access to the user's settings directory.
base=(env -i HOME="$home" TMPDIR="$home" XDG_RUNTIME_DIR="$home" XDG_CONFIG_HOME="$home/config"
      PATH="$PATH" LANG=C.UTF-8 LC_ALL=C.UTF-8 XDG_SESSION_TYPE=x11
      GTK_CSD=0 GDK_BACKEND=x11 GDK_SCALE=1 WINIT_X11_SCALE_FACTOR=1
      LIBGL_ALWAYS_SOFTWARE=1 GIO_USE_VFS=local NO_AT_BRIDGE=0
      DISPLAY="$display" XAUTHORITY="$home/auth")
printf 'add %s MIT-MAGIC-COOKIE-1 %s\n' "$display" "$(mcookie)" | "${base[@]}" xauth source -
"${base[@]}" Xvfb "$display" -auth "$home/auth" -screen 0 1920x1080x24 \
    -dpi 96 -nolisten tcp -noreset >"$out/xvfb.log" 2>&1 &
xvfb=$!
for i in {1..50}; do
    kill -0 "$xvfb"
    if [[ -S "/tmp/.X11-unix/X$number" && -e "/tmp/.X$number-lock" &&
          "$(<"/tmp/.X$number-lock")" == *"$xvfb" ]]; then break; fi
    sleep 0.1
done
[[ "$(<"/tmp/.X$number-lock")" -eq "$xvfb" ]]
"${base[@]}" OKNO_QA_XVFB_PID="$xvfb" dbus-run-session -- bash -ec '
    # A disposable D-Bus has no systemd user manager. Some distributions
    # therefore need a registry process here instead of service activation.
    reg=
    cleanup_registry() {
        if [[ -n "$reg" ]]; then
            kill "$reg" 2>/dev/null || :
            wait "$reg" || :
        fi
    }
    trap cleanup_registry EXIT
    for path in /usr/lib/at-spi2-registryd /usr/libexec/at-spi2-registryd; do
        [[ -x "$path" ]] || continue
        gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
            --method org.a11y.Bus.GetAddress >/dev/null
        "$path" >"$3/registry.log" 2>&1 &
        reg=$!
        sleep .3
        break
    done
    python3 -I "$1/check_x11.py" "$2" "$3" "$4"
' check "$here" "$bin" "$out" "$scope"
