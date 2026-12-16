"""Black-box smoke test. Not part of either app. Run via bash qa/run-x11.sh.

The only permitted display is our disposable, authenticated Xvfb server. The
only permitted clients are the two executables launched here. No pre-existing
window IDs, titles, clipboard data or command text are accepted as input.
"""
import ctypes as C
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import time

from PIL import Image, ImageChops, ImageStat


def check(ok, detail):
    if not ok:
        raise RuntimeError(detail)


def isolated_display():
    home = Path.home()
    display = os.environ.get("DISPLAY", "")
    auth = str(home / "auth")
    check(re.fullmatch(r"/tmp/okno-display\.[A-Za-z0-9]{8}", str(home)) and
          Path.cwd() == home and home.stat().st_uid == os.getuid() and
          home.stat().st_mode & 0o077 == 0, "Use bash qa/run-x11.sh")
    check(re.fullmatch(r":[0-9]+", display) and
          os.environ.get("XAUTHORITY") == auth and Path(auth).is_file() and
          "WAYLAND_DISPLAY" not in os.environ, "No private X server")
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text().strip())
    check(str(pid) == os.environ.get("OKNO_QA_XVFB_PID"), "Xvfb PID changed")
    proc = Path(f"/proc/{pid}")
    check((proc / "exe").resolve() == Path(shutil.which("Xvfb")).resolve() and
          proc.stat().st_uid == os.getuid(), "Only a private Xvfb is allowed")
    args = (proc / "cmdline").read_bytes().decode().split("\0")
    check(display in args and "-auth" in args and
          args[args.index("-auth") + 1] == auth and "-ac" not in args and
          "-nolisten" in args and args[args.index("-nolisten") + 1] == "tcp",
          "Unexpected virtual display configuration")


def command(*args, ok=True):
    return sp.run(list(map(str, args)), text=True, capture_output=True,
                  timeout=5, check=ok).stdout.strip()


def xd(*args, ok=True):
    return command("xdotool", *args, ok=ok)


def eventually(fn, label, timeout=4):
    end = time.monotonic() + timeout
    while True:
        if result := fn():
            return result
        if time.monotonic() >= end:
            raise RuntimeError(f"Timeout: {label}")
        time.sleep(0.08)


def pixel_dump(wid, w, h):
    """Read the specific synthetic client area, never a desktop/root image."""
    class XImage(C.Structure):
        _fields_ = [
            ("width", C.c_int), ("height", C.c_int), ("xoffset", C.c_int),
            ("format", C.c_int), ("data", C.c_void_p), ("byte_order", C.c_int),
            ("unit", C.c_int), ("order", C.c_int), ("pad", C.c_int),
            ("depth", C.c_int), ("stride", C.c_int), ("bpp", C.c_int),
            ("red", C.c_ulong), ("green", C.c_ulong), ("blue", C.c_ulong),
        ]

    lib = C.CDLL("libX11.so.6")
    lib.XOpenDisplay.argtypes = [C.c_char_p]
    lib.XOpenDisplay.restype = C.c_void_p
    lib.XGetImage.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_int,
                              C.c_uint, C.c_uint, C.c_ulong, C.c_int]
    lib.XGetImage.restype = C.POINTER(XImage)
    lib.XDestroyImage.argtypes = [C.POINTER(XImage)]
    lib.XCloseDisplay.argtypes = [C.c_void_p]
    conn = lib.XOpenDisplay(None)
    check(conn, "X11 connection")
    try:
        img = lib.XGetImage(conn, int(wid), 0, 0, w, h, 0xFFFFFFFF, 2)
        check(img, "Read synthetic window")
        try:
            x = img.contents
            check((x.width, x.height, x.byte_order, x.bpp, x.stride) ==
                  (w, h, 0, 32, w * 4) and
                  (x.red, x.green, x.blue) == (0xFF0000, 0xFF00, 0xFF),
                  "Unexpected Xvfb image format")
            return Image.frombytes("RGB", (w, h), C.string_at(x.data, h * x.stride),
                                   "raw", "BGRX")
        finally:
            lib.XDestroyImage(img)
    finally:
        lib.XCloseDisplay(conn)


def usage(pid):
    root = Path(f"/proc/{pid}")
    stat = (root / "stat").read_text().rsplit(")", 1)[1].split()
    ticks = int(stat[11]) + int(stat[12])
    data = {}
    for line in (root / "smaps_rollup").read_text().splitlines():
        if line.startswith(("Rss:", "Pss:", "Private_Dirty:")):
            tag, size, _ = line.split()
            data[tag[:-1].lower() + "_kib"] = int(size)
    data.update(threads=int(stat[17]), fds=len(list((root / "fd").iterdir())))
    status = (root / "status").read_text()
    data["peak_rss_kib"] = int(re.search(r"VmHWM:\s*(\d+)", status)[1])
    children = set()
    for path in (root / "task").glob("*/children"):
        try:
            children.update(path.read_text().split())
        except FileNotFoundError:
            continue  # short-lived app thread completed during sampling
    data["child_processes"] = len(children)
    return ticks, data


def startup_cli():
    cli = BIN / APP
    env = {"HOME": str(Path.home()), "LANG": "C.UTF-8"}
    for flag, code in (("--version", 0), ("--help", 0), ("--unknown", 1)):
        r = sp.run([cli, flag], env=env, text=True, capture_output=True, timeout=3)
        check(r.returncode == code and (r.stdout or r.stderr), f"CLI {flag}")
    for executable in (cli, BIN / "okno-fixture"):
        r = sp.run([executable], env=env, text=True, capture_output=True, timeout=5)
        check(r.returncode == 1 and "panicked" not in r.stderr,
              f"Missing display must fail gracefully: {executable.name}: {r.stderr[:240]}")
    passed("Help/version, invalid option, no display")


class Client:
    def __init__(self, kind, *args):
        is_app = kind == APP
        check(is_app or kind == "okno-fixture", "Unexpected client")
        self.title = "skyfade" if is_app else (
            "Okno Fixture 2" if "--second" in args else "Okno Fixture")
        self.path = OUT / f"{len(CLIENTS):02d}-{kind}.log"
        start = time.monotonic()
        with self.path.open("xb") as log:
            self.p = sp.Popen([BIN / kind, *args], stdout=log, stderr=sp.STDOUT,
                              preexec_fn=inet_guard if PROVIDERS else None)
        CLIENTS.append(self)

        def find():
            check(self.p.poll() is None, f"{kind} exited; inspect {self.path.name}")
            ids = xd("search", "--onlyvisible", "--pid", self.p.pid, ok=False)
            for wid in ids.splitlines():
                if xd("getwindowname", wid, ok=False) == self.title:
                    return wid
            return None

        self.wid = eventually(find, f"Map {kind}", timeout=12)
        self.map_ms = round((time.monotonic() - start) * 1000)
        self.owner()
        x, y = ((42, 75) if is_app else
                (1260, 535 if "--second" in args else 65))
        xd("windowmove", self.wid, x, y)
        self.activate()
        time.sleep(0.25)
        dims = (1110, 720) if is_app else (480, 300)
        check(self.size() == dims, f"{kind} size {self.size()}, expected {dims}")
        if not is_app:
            eventually(lambda: "READY" in self.events(), "Fixture readiness")

    def owner(self):
        check(self.p.poll() is None and
              xd("getwindowpid", self.wid) == str(self.p.pid) and
              xd("getwindowname", self.wid) == self.title, "Client identity changed")

    def size(self):
        geo = xd("getwindowgeometry", "--shell", self.wid)
        values = dict(line.split("=", 1) for line in geo.splitlines() if "=" in line)
        return int(values["WIDTH"]), int(values["HEIGHT"])

    def activate(self):
        self.owner()
        xd("windowactivate", "--sync", self.wid)
        eventually(lambda: xd("getactivewindow") == self.wid, "Activate fixture")

    def click(self, x, y):
        self.owner()
        check(xd("getactivewindow") == self.wid, "Unexpected active window")
        w, h = self.size()
        check(0 <= x < w and 0 <= y < h, "Outside synthetic client")
        xd("mousemove", "--window", self.wid, x, y)
        time.sleep(0.05)
        xd("click", "1")
        time.sleep(0.10)

    def capture(self, name=None):
        self.owner()
        im = pixel_dump(self.wid, *self.size())
        if name:
            im.save(OUT / f"{name}.png")
        return im

    def close(self):
        self.activate()
        xd("key", "alt+F4")
        check(self.p.wait(timeout=4) == 0, "Normal close failed")

    def events(self):
        return [s for s in self.path.read_text(errors="replace").splitlines()
                if re.fullmatch(r"READY|(?:TEXT|CLICK) [0-9]+", s)]


def passed(name):
    print(f"PASS {name}", flush=True)
    REPORT["passed"].append(name)


def idle(app, seconds):
    # Allow startup, tooltip, texture upload and font cache work to finish.
    time.sleep(2)
    start = time.monotonic()
    t0, first = usage(app.p.pid)
    time.sleep(seconds)
    t1, last = usage(app.p.pid)
    elapsed = time.monotonic() - start
    return {"start": first, "end": last, "ticks": t1 - t0,
            "seconds": round(elapsed, 3), "ticks_per_second": os.sysconf("SC_CLK_TCK"),
            "cpu_percent_of_one_core": round(100 * (t1 - t0) /
                                             os.sysconf("SC_CLK_TCK") / elapsed, 3)}


DARK = (27, 28, 30)
LIGHT = (253, 253, 252)
OK = (183, 181, 255)
ERROR = (255, 154, 144)
READY = (175, 176, 178)
AMBER = (246, 199, 125)
STOP = (1044, 31)
PLAN = (547, 602)
CONFIRM = (207, 635)
PICK = (844, 439)
THEMES = (100, 688)
SAVE = (960, 684)
REDUCE = (1027, 92)
SAGE = (231, 240, 231)
CUSTOM = (217, 237, 220)
CHAT = (97, 238)
NEW = (100, 85)
EDITOR = (100, 126)
PREVIEW = (611, 244, 1078, 537)


def near(pixel, color):
    return max(abs(a - b) for a, b in zip(pixel, color)) <= 10


def pixels(im, color, region):
    colors = im.crop(region).getcolors(65536)
    return sum(count for count, value in colors or [] if near(value, color))


def mad(a, b):
    return round(sum(ImageStat.Stat(ImageChops.difference(a, b)).mean) / 3, 3)


def settings():
    root = Path(os.environ["XDG_CONFIG_HOME"])
    check(root == Path.home() / "config", "Not the QA settings directory")
    folder = root / "Skyfade"
    path = folder / "themes.json"
    check(path.is_file() and not path.is_symlink() and
          path.stat().st_mode & 0o077 == 0, "Missing or permissive theme permissions")
    check(set(folder.iterdir()) == {path}, "Unexpected app settings file or stale temporary file")
    data = json.loads(path.read_text())
    check(set(data) == {"version", "preset", "selected", "reduced_motion", "custom"},
          "Unexpected persistent data")
    for profile in data["custom"]:
        check(set(profile) == {"name", "background", "surface", "text", "accent"},
              "Theme stores more than name and colors")
    return data


class Controller(Client):
    def __init__(self, *flags):
        super().__init__(APP, *flags)
        eventually(lambda: self.capture().getpixel((405, 75)) in (DARK, LIGHT, CUSTOM),
                   "First frame rendered")
        time.sleep(0.25)

    def status(self, color, timeout=4):
        # The status is rendered as actual text, not an automation hook.
        eventually(lambda: pixels(self.capture(), color, (80, 675, 575, 712)) > 8,
                   f"Controller status text {color}", timeout=timeout)

    def bg(self, color):
        eventually(lambda: self.capture().getpixel((406, 75)) == color,
                   f"Theme background {color}")

    def type(self, x, y, literal):
        self.click(x, y)
        check(xd("getactivewindow") == self.wid, "Text no longer targets our own client")
        xd("key", "ctrl+a")
        xd("type", "--delay", "26", literal)
        time.sleep(0.15)

    def select(self, target):
        self.activate()
        self.click(*STOP)
        self.click(*PICK)
        self.status(READY)
        self.click(770, 158)  # Only test editor
        self.status(OK)
        original = target.capture()
        before = self.capture().crop(PREVIEW).resize(original.size)
        check(mad(before, original) > 10, "Selection captured without a separate click")
        self.click(*PICK)
        self.status(OK)
        self.verify_preview(target)

    def verify_preview(self, target):
        # Native scaled path must show this editor, not a blank/other window.
        original = target.capture()
        preview = self.capture().crop(PREVIEW).resize(original.size)
        mean = mad(original, preview)
        REPORT.setdefault("thumbnail_mad", []).append(mean)
        if mean > 15:
            preview.save(OUT / "failure-preview.png")
            original.save(OUT / "failure-fixture.png")
            raise RuntimeError(f"Bad synthetic preview: mean pixel error {mean}/255")

    def propose(self, command_text=None):
        if command_text is None:
            self.click(844, 457)  # Inside the scaled button centered on (240,218)
        else:
            self.type(260, 538, command_text)
        self.click(*PLAN)
        self.status(READY)
        eventually(lambda: near(self.capture().getpixel((119, 633)), OK),
                   "Prepared card visible before explicit confirmation")

    def approve(self):
        self.click(*CONFIRM)
        self.status(AMBER)
        return time.monotonic()


def themes_and_chat():
    app = Controller()
    REPORT["time_to_mapped_window_ms"] = app.map_ms
    start = app.capture("02-start")
    REPORT["idle_fresh"] = idle(app, 12 if SOAK else 4)
    app.click(100, 646)  # Local help, no model request.
    time.sleep(0.3)
    history = app.capture("03-help")
    main = (265, 100, 1040, 478)
    check(mad(start.crop(main), history.crop(main)) > 1., "Help not visible")
    app.click(*NEW)
    time.sleep(0.3)
    check(mad(start.crop(main), app.capture().crop(main)) < 0.6,
          "New chat kept prior messages")
    app.click(*CHAT)
    time.sleep(0.3)
    check(mad(history.crop(main), app.capture().crop(main)) < 0.6,
          "Previous chat was not reselected")
    app.click(194, 238)
    app.click(194, 238)
    time.sleep(0.3)
    check(mad(start.crop(main), app.capture().crop(main)) < 0.6,
          "Double-confirm chat deletion")
    passed("New chat, switch, remove with confirmation, offline help")

    # Retain this session's synthetic chat while changing appearance.
    app.click(100, 646)
    app.type(650, 540, "NoHistoryOnDisk827")
    app.click(*THEMES)
    app.click(820, 580)  # Sage sample
    app.bg(SAGE)
    app.click(*REDUCE)
    app.capture("04-theme")
    app.type(521, 326, "d9eddc")
    app.bg(CUSTOM)
    app.click(*SAVE)
    profile = settings()
    check(profile["reduced_motion"] and profile["selected"] and
          any(p["name"] == profile["selected"] and p["background"] == list(CUSTOM)
              for p in profile["custom"]), "Custom colors or motion setting not committed")
    app.click(*THEMES)
    app.click(576, 153)
    app.bg(DARK)
    xd("key", "Escape")
    app.bg(CUSTOM)
    check(settings() == profile, "Cancel overwrote profile")
    app.close()
    check("NoHistoryOnDisk827" not in json.dumps(settings()), "Draft leaked to settings")
    app = Controller()
    app.bg(CUSTOM)
    check(settings() == profile, "Custom profile not applied on restart")
    fresh = app.capture("05-reopened")
    check(pixels(fresh, CUSTOM, (330, 369, 400, 409)) < 800,
          "New session did not restore the blank welcome composer")
    REPORT["idle_reduced_motion"] = idle(app, 12 if SOAK else 4)
    passed("Custom color live edit, Cancel, save, reopen, no old conversation or draft")

    app.click(*THEMES)
    app.click(753, 153)
    app.bg(LIGHT)
    app.click(*SAVE)
    check(settings()["preset"] == "light" and settings()["selected"] is None,
          "Light preset not applied")
    app.capture("06-light")
    app.click(*THEMES)
    app.click(576, 153)
    app.click(*REDUCE)
    app.click(*SAVE)
    app.bg(DARK)
    check(settings()["preset"] == "dark" and not settings()["reduced_motion"],
          "Dark preset or motion state incorrect")
    passed("Switch light and dark presets, restore normal motion")
    for w, h in ((790, 600), (790, 930), (1110, 720)):
        xd("windowsize", "--sync", app.wid, w, h)
        eventually(lambda: app.size() == (w, h), "Controller resize")
        time.sleep(0.3)
        if w == 790:
            app.capture(f"07-size-{w}x{h}")
            app.click(29, h - 32)
            time.sleep(0.3)
            app.capture(f"07-theme-{w}x{h}")
            xd("key", "Escape")
    passed("Minimum and portrait window, themes panel and return to 1110 x 720")
    app.close()


def exercise():
    themes_and_chat()
    app = Controller("--demo")
    app.capture("08-training")
    app.click(844, 390)
    app.click(*PLAN)
    app.status(READY)
    app.click(466, 635)
    check(near(app.capture().getpixel((662, 291)), (35, 38, 53)),
          "Reject did not leave the training switch off")
    app.click(*PLAN)
    app.click(*CONFIRM)
    app.status(OK)
    check(near(app.capture().getpixel((662, 291)), (240, 231, 208)),
          "Training light did not switch on")
    app.capture("08-training-result")
    app.close()
    passed("Training mode: marker, review, reject, confirm, visible light, normal exit")

    app = Controller()
    app.click(*EDITOR)
    app.click(*PICK)
    app.status(AMBER)
    app.click(*STOP)
    passed("No supported editor: empty picker")
    editor = Client("okno-fixture")
    app.select(editor)
    editor.capture("09-editor")
    app.capture("10-preview")
    app.propose()
    app.capture("11-review")
    check(editor.events() == ["READY"], "Unexpected effect before confirmation")
    app.approve()
    app.capture("12-countdown")
    app.click(*STOP)
    app.status(READY)
    editor.activate()
    time.sleep(4.5)
    check(editor.events() == ["READY"], "Stop did not cancel")
    passed("No action on preview or card; Stop during countdown")

    app.select(editor)
    app.propose("click 240 218")
    app.approve()
    other = Client("okno-fixture", "--second")
    app.status(ERROR, timeout=7)
    check(editor.events() == other.events() == ["READY"], "Wrong focus")
    other.close()
    passed("Wrong active window: neither editor receives an action")

    app.select(editor)
    app.propose()
    app.approve()
    editor.activate()
    for w in (542, 480):
        xd("windowsize", "--sync", editor.wid, w, 300)
        eventually(lambda: editor.size() == (w, 300), "Fixture resized")
    app.status(ERROR, timeout=7)
    check(editor.events() == ["READY"], "Stale geometry accepted")
    passed("Resize and restore: stale approval refused")

    app.select(editor)
    app.propose("type Okno42")
    approved = app.approve()
    editor.activate()
    app.status(OK, timeout=8)
    check(time.monotonic() - approved >= 3.4, "Countdown too short")
    eventually(lambda: "TEXT 6" in editor.events(), "Exactly six characters")
    check(editor.events()[-1] == "TEXT 6" and "CLICK 1" not in editor.events(),
          "Unexpected effect during text entry")
    passed("Literal text appears in focused editable field after confirmation")

    app.select(editor)
    app.propose()
    app.approve()
    editor.activate()
    app.status(OK, timeout=8)
    eventually(lambda: "CLICK 1" in editor.events(), "One button click")
    events = editor.events()
    editor.capture("13-result")
    app.activate()
    app.click(*CONFIRM)
    editor.activate()
    time.sleep(4.5)
    check(editor.events() == events and events.count("CLICK 1") == 1 and
          "CLICK 2" not in events, "Confirmation replay")
    passed("Scaled preview maps to native button; cannot replay consumed approval")

    if SOAK:
        soak(app, editor)
    app.select(editor)
    app.propose()
    app.approve()
    editor.close()
    replacement = Client("okno-fixture")
    app.status(ERROR, timeout=8)
    check(replacement.events() == ["READY"], "Approval followed a replacement")
    passed("Closing then reopening same title during countdown")
    app.select(replacement)
    app.propose()
    app.approve()
    app.close()
    replacement.activate()
    time.sleep(4.5)
    check(replacement.events() == ["READY"], "Action after app exit")
    replacement.close()
    passed("Closing controller cancels countdown; both processes exit normally")


def soak(app, editor):
    before = editor.events()
    app.select(editor)
    app.propose()
    start = time.monotonic()
    time.sleep(24)
    app.status(AMBER, timeout=7)
    REPORT["expired_after_seconds"] = round(time.monotonic() - start, 2)
    check(editor.events() == before, "Expired proposal acted")
    passed("Proposal expires before the 30 s lease can be exceeded")
    samples = []
    for n in range(20):
        app.select(editor)
        app.click(990, 97)  # Сделать новый снимок
        app.status(OK)
        app.verify_preview(editor)
        app.click(29, 85)  # Новый чат, clear existing snapshot
        app.click(*CHAT)
        app.click(*THEMES)
        app.click(753, 153)  # Preview light, then cancel
        app.bg(LIGHT)
        xd("key", "Escape")
        app.bg(DARK)
        app.click(*EDITOR)
        if n in (0, 4, 9, 14, 19):
            samples.append({"cycles": n + 1, **usage(app.p.pid)[1]})
    REPORT["mixed_workload"] = samples
    check(samples[-1]["fds"] <= samples[0]["fds"] + 3, "File descriptor leak")
    check(samples[-1]["threads"] <= samples[0]["threads"] + 3, "Thread leak")
    check(all(s["child_processes"] == 0 for s in samples), "Unexpected child process")
    app.click(*STOP)
    app.status(READY)
    REPORT["idle_after_stop"] = idle(app, 15)
    check(editor.events() == before, "Unrequested actions")
    passed("20 snapshot/re-take/clear/chat/theme cycles, bounded FDs/threads, idle after Stop")


def negative_cases():
    app = Controller()
    locked = Client("okno-fixture", "--read-only")
    app.activate()
    app.click(*EDITOR)
    app.select(locked)
    app.propose("type Okno42")
    app.approve()
    locked.activate()
    app.status(ERROR, timeout=8)
    check(locked.events() == ["READY"], "Read-only editor modified")
    passed("Read-only editor refuses insertion")
    locked.close()

    ed = Client("okno-fixture")
    app.select(ed)
    app.propose()
    app.approve()
    ed.activate()
    ed.click(239, 218)  # Change the button label after preview, from the test window.
    expected = ["READY", "CLICK 1"]
    eventually(lambda: ed.events() == expected, "Manual fixture button change")
    app.status(ERROR, timeout=8)
    check(ed.events() == expected, "Stale click was dispatched")
    passed("Changed button after preview invalidates approved click")
    app.select(ed)
    app.type(260, 538, "click 480 218")
    app.click(*PLAN)
    app.status(ERROR)
    check(ed.events() == expected, "Invalid coordinate executed")
    passed("Right edge above max index rejected")
    for name in ("Escape", "cancel button"):
        app.select(ed)
        app.propose("type Okno42")
        app.approve()
        if name == "Escape":
            xd("key", "Escape")
        else:
            app.click(466, 615)
        app.status(READY)
        ed.activate()
        time.sleep(4.5)
        check(ed.events() == expected, "Cancellation triggered an action")
        passed(f"{name} during countdown leaves test window unchanged")
    app.close()
    ed.close()


def inet_guard():
    """Only for this disposable child: abort at the first IPv4/IPv6 socket."""
    import resource
    import socket

    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))

    class ArgCompare(C.Structure):
        _fields_ = [("arg", C.c_uint), ("op", C.c_int),
                    ("a", C.c_uint64), ("b", C.c_uint64)]

    seccomp = C.CDLL("libseccomp.so.2")
    seccomp.seccomp_init.argtypes = [C.c_uint32]
    seccomp.seccomp_init.restype = C.c_void_p
    seccomp.seccomp_syscall_resolve_name.argtypes = [C.c_char_p]
    seccomp.seccomp_rule_add_array.argtypes = [
        C.c_void_p, C.c_uint32, C.c_int, C.c_uint, C.POINTER(ArgCompare)]
    seccomp.seccomp_load.argtypes = [C.c_void_p]
    seccomp.seccomp_release.argtypes = [C.c_void_p]
    policy = seccomp.seccomp_init(0x7fff0000)  # SCMP_ACT_ALLOW
    check(policy, "Initialize local-only network guard")
    try:
        nr = seccomp.seccomp_syscall_resolve_name(b"socket")
        check(nr >= 0, "No socket call on this Linux architecture")
        for family in (socket.AF_INET, socket.AF_INET6):
            rule = ArgCompare(0, 4, family, 0)  # SCMP_CMP_EQ
            check(seccomp.seccomp_rule_add_array(
                policy, 0x80000000, nr, 1, C.byref(rule)) == 0,
                "Failed to restrict networking for QA client")
        check(seccomp.seccomp_load(policy) == 0, "Network guard not active")
    finally:
        seccomp.seccomp_release(policy)


def verify_guard():
    import signal
    for family in ("AF_INET", "AF_INET6"):
        # No connect(), bind() or data transfer; only request an empty socket.
        p = sp.run([sys.executable, "-I", "-c",
                    "import socket; socket.socket(socket." + family + ")"],
                   preexec_fn=inet_guard, capture_output=True, timeout=4)
        check(p.returncode == -signal.SIGSYS, "Cannot verify QA network guard")
    passed("Confirmed IPv4 and IPv6 socket attempts abort the disposable child")


def provider_profiles():
    verify_guard()
    root = Path(os.environ["XDG_CONFIG_HOME"])
    check(root == Path.home() / "config", "Not the QA settings directory")
    folder = root / "Skyfade"
    path = folder / "providers.json"
    app = Controller()
    local = app.capture("provider-start")
    # Exercise Shift+Enter before even configuring an external profile.
    # A mistaken send to the local model would trip the socket guard.
    app.type(645, 367, "First line")
    xd("key", "shift+Return")
    xd("type", "--delay", "20", "Second line")
    time.sleep(0.35)
    lines = app.capture("multiline")
    check(pixels(lines, (239, 240, 242), (334, 356, 490, 378)) > 6 and
          pixels(lines, (239, 240, 242), (334, 378, 490, 405)) > 6,
          "Shift+Enter did not produce two unsent lines")
    xd("key", "Escape")
    passed("Shift+Enter creates a second line without sending the draft")
    app.click(100, 604)
    app.click(976, 97)
    app.click(957, 155)  # Свой API
    app.type(540, 222, "Skyfade Test")
    app.type(551, 292, "https://api.skyfade.example/v1")
    app.type(536, 432, "sample-model-v1")

    # Empty field must differ from masked content. Same-length inputs of
    # very different widths must have identical rendered pixels after blur.
    area = (318, 348, 891, 378)
    blank = app.capture().crop(area)
    first, second = "WWWWMMMMQQQQ1234", "iiiiiiiiiiii1234"
    renders = []
    for value in (first, second):
        app.type(520, 362, value)
        app.click(536, 432)
        time.sleep(0.3)
        renders.append(app.capture().crop(area))
    check(mad(blank, renders[0]) > 0.3 and mad(*renders) == 0,
          "The test key is absent or not masked")
    app.capture("provider-form")
    app.click(958, 684)  # Save, not the separate network/catalog button.
    eventually(path.is_file, "Provider profile saved")
    check(path.stat().st_mode & 0o077 == 0 and not path.is_symlink(),
          "Provider settings permission")
    raw = path.read_text()
    profile = json.loads(raw)
    check(set(profile) == {"version", "profiles", "next_id"} and
          profile["profiles"] == [{
              "id": 1, "kind": "custom", "name": "Skyfade Test",
              "endpoint": "https://api.skyfade.example/v1", "model": "sample-model-v1"
          }], "Expected only public profile metadata")
    check(first not in raw and second not in raw, "Test key saved")
    passed("Two same-length test keys masked identically, only public metadata stored")
    app.capture("provider-list")
    app.click(975, 318)  # Explicit selection, never send a message.
    time.sleep(0.4)
    selected = app.capture("provider-selected")
    chip = (785, 10, 989, 55)
    check(mad(selected.crop(chip), local.crop(chip)) > 1., "Remote chip not shown")
    app.click(100, 604)
    app.click(971, 235)  # Return to local provider.
    time.sleep(0.4)
    check(mad(app.capture().crop(chip), local.crop(chip)) < 0.6,
          "Local profile did not return")
    app.click(100, 604)
    app.click(975, 318)
    time.sleep(0.35)
    app.close()
    check(path.read_text() == raw, "Active provider persisted")
    passed("Explicit remote selection and local switch with IPv4/IPv6 forbidden")

    app = Controller()
    check(mad(app.capture().crop(chip), local.crop(chip)) < 0.6,
          "Local provider not restored on startup")
    app.click(100, 604)
    app.click(975, 318)  # «Указать ключ»: must reopen the blank key form.
    time.sleep(0.3)
    denied = app.capture("provider-needs-key")
    check(mad(denied.crop(area), blank) < 0.4,
          "The provider did not return to a blank key field")
    app.click(360, 685)
    check(path.read_text() == raw, "Single click removed profile")
    app.click(360, 685)
    check(json.loads(path.read_text())["profiles"] == [], "Confirmed removal failed")
    app.close()
    for entry in folder.iterdir():
        check(entry.is_file() and entry.stat().st_size <= 65536,
              "Unexpected profile data")
        for value in (first, second):
            check(value.encode() not in entry.read_bytes(), "Test key persisted")
    for client in CLIENTS:
        check(first not in client.path.read_text() and second not in client.path.read_text(),
              "Test key leaked into app logs")
    passed("Restart requires a fresh key, local default restored, double-confirm removal")


def run():
    check(sys.platform == "linux", "Linux QA only")
    isolated_display()
    for path in (BIN / APP, BIN / "okno-fixture"):
        REPORT[path.name] = {"size_bytes": path.stat().st_size,
                             "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
    props = command("xdpyinfo")
    check(all(s in props for s in ("XTEST", "X-Resource", "Composite", "1920x1080")),
          "Missing X11 test extensions")
    REPORT["environment"] = "Linux, Xvfb 1920x1080x24, xfwm4 compositor off, software GL"
    if shutil.which("glxinfo"):
        REPORT["glxinfo"] = [s for s in command("glxinfo", "-B").splitlines()
                             if s.startswith(("OpenGL vendor", "OpenGL renderer",
                                              "OpenGL version", "direct rendering:"))]
    startup_cli()
    with (OUT / "wm.log").open("xb") as log:
        wm = sp.Popen(["xfwm4", "--compositor=off"], stdout=log, stderr=sp.STDOUT)
    try:
        eventually(lambda: "window id #" in command(
            "xprop", "-root", "_NET_SUPPORTING_WM_CHECK"), "Private window manager", timeout=15)
        passed("Authenticated Xvfb and private window manager")
        try:
            if PROVIDERS:
                provider_profiles()
            else:
                exercise()
                if SOAK:
                    negative_cases()
        except Exception:
            for i, client in enumerate(CLIENTS):
                if client.p.poll() is None:
                    client.capture(f"failure-{i:02d}")
            raise
    finally:
        for item in reversed(CLIENTS):
            if item.p.poll() is None:
                # Only children spawned for this test.
                item.p.terminate()
                try:
                    item.p.wait(timeout=2)
                except sp.TimeoutExpired:
                    item.p.kill()
                    item.p.wait()
        if wm.poll() is None:
            wm.terminate()
            try:
                wm.wait(timeout=3)
            except sp.TimeoutExpired:
                wm.kill()
                wm.wait()


if __name__ == "__main__":
    isolated_display()
    BIN, OUT = map(Path, sys.argv[1:3])
    APP = "skyfade" if (BIN / "skyfade").is_file() else "okno-assistant"
    SOAK = sys.argv[3] == "--soak"
    PROVIDERS = sys.argv[3] == "--providers"
    REPORT = {"passed": [], "status": "FAILED"}
    CLIENTS = []
    try:
        run()
        REPORT["status"] = "PASS"
    finally:
        (OUT / "qa.json").write_text(json.dumps(REPORT, indent=2, ensure_ascii=False))
