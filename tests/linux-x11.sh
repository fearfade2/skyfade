#!/usr/bin/env bash
# Linux backend tests, independent of the GUI coordinates and window theme.
# Run: bash tests/linux-x11.sh   (CARGO_NET_OFFLINE=true if already fetched).
set -euo pipefail
umask 077
cd -- "$(dirname -- "$0")/.."
for exe in cargo rustc python3 Xvfb xvfb-run xauth xdotool dbus-run-session gdbus timeout; do
    command -v "$exe" >/dev/null || { echo "Missing backend test tool: $exe" >&2; exit 2; }
done
built=$(cargo test --locked --bin okno-assistant --no-run --message-format=json |
    python3 -I -c '
import json,sys
paths = [m["executable"] for m in map(json.loads, sys.stdin)
         if m.get("executable") and m["profile"].get("test")]
if len(paths) != 1: sys.exit("Expected a single, native Rust test binary")
print(paths[0])')
dir=$(mktemp -d /tmp/okno-x11-backend.XXXXXXXX)
cleanup() {
    python3 -I -c 'import shutil,sys;shutil.rmtree(sys.argv[1])' "$dir"
}
trap cleanup EXIT
install -m 700 -- "$built" "$dir/check"
rustc --edition 2021 tests/fixtures/main.rs -o "$dir/okno-fixture"

for mode in bare xfwm4 no-composite; do
    if [[ $mode == xfwm4 ]] && ! command -v xfwm4 >/dev/null; then
        echo 'SKIP managed window check: xfwm4 is not installed'
        continue
    fi
    echo "X11 native checks: $mode"
    home=$dir/$mode
    mkdir -p "$home/runtime" "$home/tmp"
    args='-screen 0 1280x720x24 -nolisten tcp'
    if [[ $mode == no-composite ]]; then args+=' -extension Composite'; fi
    # The test runner never uses the real DISPLAY, D-Bus or editor session.
    env -i HOME="$home" TMPDIR="$home/tmp" PATH=/usr/bin:/bin LANG=C.UTF-8 \
        XDG_RUNTIME_DIR="$home/runtime" XDG_SESSION_TYPE=x11 \
        GIO_USE_VFS=local GDK_BACKEND=x11 GDK_SCALE=1 GTK_CSD=0 NO_AT_BRIDGE=0 \
        xvfb-run -a -s "$args" dbus-run-session -- \
        timeout 55s bash -s -- "$mode" "$dir" <<'CASES'
set -euo pipefail
mode=$1
trap 'echo "Failure in isolated X11 case $mode at line $LINENO" >&2' ERR
cd -- "$2"
[[ "$DISPLAY" =~ ^:([0-9]+)$ && "$XAUTHORITY" == "$TMPDIR/"* ]]
read -r pid <"/tmp/.X${DISPLAY#:}-lock"
[[ $pid =~ ^[0-9]+$ ]]
[[ "$(basename "$(readlink "/proc/$pid/exe")")" == Xvfb ]]
export OKNO_LINUX_FIXTURE_X11=1
children=()
cleanup() {
    for p in "${children[@]}"; do kill "$p" 2>/dev/null || :; done
    wait || :
}
trap cleanup EXIT

# Some private D-Bus sessions lack systemd service activation.
for path in /usr/lib/at-spi2-registryd /usr/libexec/at-spi2-registryd; do
    [[ -x "$path" ]] || continue
    gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
        --method org.a11y.Bus.GetAddress >/dev/null
    "$path" >"$HOME/registry.log" 2>&1 &
    children+=("$!")
    sleep .25
    break
done
if [[ $mode == xfwm4 ]]; then
    xfwm4 --compositor=off >"$HOME/wm.log" 2>&1 &
    children+=("$!")
    for _ in {1..250}; do
        if xprop -root _NET_SUPPORTING_WM_CHECK | grep -q 'window id'; then break; fi
        sleep .03
    done
    xprop -root _NET_SUPPORTING_WM_CHECK | grep -q 'window id'
fi
./okno-fixture >"$HOME/a.log" &
export OKNO_LINUX_FIXTURE_PID=$!
children+=("$!")
./okno-fixture --second --read-only >"$HOME/b.log" &
export OKNO_LINUX_SECOND_PID=$!
children+=("$!")
find_window() {
    timeout 10s xdotool search --all --sync --onlyvisible --pid "$1" --name "$2"
}
a=$(find_window "$OKNO_LINUX_FIXTURE_PID" '^Okno Fixture$')
b=$(find_window "$OKNO_LINUX_SECOND_PID" '^Okno Fixture 2$')
[[ "$a" =~ ^[0-9]+$ && "$b" =~ ^[0-9]+$ && $a != "$b" ]]
sleep .3
timeout 5s xdotool windowmove "$a" 80 80 windowmove "$b" 630 80
focus() {
    if [[ $mode == xfwm4 ]]; then
        timeout 5s xdotool windowactivate --sync "$1"
    else
        timeout 5s xdotool windowfocus --sync "$1"
    fi
    sleep .25
}
run() {
    OKNO_LINUX_FIXTURE_MODE="$1" timeout 10s ./check --ignored --nocapture \
        --exact linux::tests::isolated_x11_fixture | tee "$HOME/result"
    grep -q '1 passed; 0 failed' "$HOME/result"
}
sleep .3
focus "$a"
if [[ $mode == no-composite ]]; then
    run nocomposite
    [[ $(<"$HOME/a.log") == READY && $(<"$HOME/b.log") == READY ]]
    exit
fi
if [[ $mode == bare ]]; then
    run mutations
    focus "$a"
fi
AT_SPI_BUS_ADDRESS="unix:path=$HOME/missing-bus" run noatspi
run main
focus "$b"
run wrongfocus
run readonly
run overlap
initial=$(grep -o "FixtureDigest [0-9]*" "$HOME/result")
timeout 5s xdotool windowmove "$b" 80 80 windowraise "$b"
sleep .3
run overlap
[[ $(grep -o "FixtureDigest [0-9]*" "$HOME/result") == "$initial" ]]
echo "Verified identical selected-window pixels behind another fixture."
[[ $(<"$HOME/a.log") == $'READY\nTEXT 13\nCLICK 1' && $(<"$HOME/b.log") == READY ]]
echo 'Verified one Unicode insertion, one click, no changes in the other window.'
CASES
done

