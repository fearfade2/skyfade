//! Isolated, headful Chromium transport for the browser command worker.
//! The caller owns consent and the closed CDP protocol. This module owns only
//! the true system binary, its fresh private profile, two anonymous pipes,
//! cancellation/deadlines, and teardown of the session it started.
use crate::browser_session::Transport;
use std::ffi::{c_char, c_int, c_uint, c_ulong, CStr, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const SYSTEM_BINARIES: &[&str] = &["/usr/lib/chromium/chromium"];
const MAX_COMMAND: usize = 64 * 1024;
const MAX_FRAME: usize = 2 * 1024 * 1024;
const WAIT_TICK: Duration = Duration::from_millis(25);
const MAX_WAIT: Duration = Duration::from_secs(12);

const BLOCKED: &str = "Изолированный Chromium недоступен в этом сеансе.";
const LAUNCH: &str = "Не удалось открыть изолированный Chromium с включённой песочницей.";
const CANCELLED: &str = "Действие в браузере отменено.";
const TIMEOUT: &str = "Изолированный браузер не ответил вовремя.";
const CHANNEL: &str = "Изолированный браузер закрыл или повредил канал.";
const SIZE: &str = "Сообщение браузера превысило безопасный предел.";

const O_CLOEXEC: c_int = 0o2_000_000;
const O_NONBLOCK: c_int = 0o4_000;
const F_GETFL: c_int = 3;
const F_SETFL: c_int = 4;
const F_DUPFD_CLOEXEC: c_int = 1030;

const PR_SET_PDEATHSIG: c_int = 1;
const PR_SET_NO_NEW_PRIVS: c_int = 38;
const CLOSE_RANGE_CLOEXEC: c_int = 1 << 2;
const SIGTERM: c_int = 15;
const SIGKILL: c_int = 9;

const POLLIN: i16 = 0x001;
const POLLOUT: i16 = 0x004;
const POLLERR: i16 = 0x008;
const POLLHUP: i16 = 0x010;
const POLLNVAL: i16 = 0x020;

#[repr(C)]
struct CapHeader {
    version: u32,
    pid: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

// Native Linux user-space ABI. Use only these process/anonymous pipe operations;
// no shell, external helper to spawn, listener, or attach-to-browser API.
unsafe extern "C" {
    fn capset(hdr: *mut CapHeader, data: *const CapData) -> c_int;
    fn close_range(first: c_uint, last: c_uint, flags: c_int) -> c_int;
    fn dup2(old: c_int, new: c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn getppid() -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn mkdtemp(path: *mut c_char) -> *mut c_char;
    fn pipe2(fds: *mut c_int, flags: c_int) -> c_int;
    fn poll(fds: *mut PollFd, count: c_ulong, timeout: c_int) -> c_int;
    fn prctl(option: c_int, ...) -> c_int;
    fn setsid() -> c_int;
}

fn protected(meta: &fs::Metadata) -> bool {
    meta.uid() == 0 && meta.mode() & 0o6022 == 0
}

fn trusted_binary(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if !path.is_absolute()
        || !parent
            .ancestors()
            .all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && protected(&m)))
    {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.mode() & 0o111 != 0o111 || !protected(&meta) {
        return false;
    }
    let mut sig = [0; 4];
    File::open(path).is_ok_and(|mut file| {
        file.metadata().is_ok_and(|actual| {
            actual.dev() == meta.dev() && actual.ino() == meta.ino() && protected(&actual)
        }) && file.read_exact(&mut sig).is_ok()
            && sig == *b"\x7fELF"
    })
}

fn unprivileged(status: &str) -> Option<u32> {
    fn all_same_nonzero(line: &str) -> Option<u32> {
        let mut ids = line.split_ascii_whitespace().map(str::parse::<u32>);
        let first = ids.next()?.ok()?;
        (first != 0
            && ids.by_ref().take(3).filter(|x| *x == Ok(first)).count() == 3
            && ids.next().is_none())
        .then_some(first)
    }
    let field = |key| status.lines().find_map(|line| line.strip_prefix(key));
    let uid = all_same_nonzero(field("Uid:")?)?;
    all_same_nonzero(field("Gid:")?)?;
    u64::from_str_radix(field("CapInh:")?.trim(), 16).ok()?;
    // Some ordinary desktop processes have an inheritable capability mask but
    // no actual privileges. The child clears that mask completely before exec.
    for key in ["CapPrm:", "CapEff:", "CapAmb:"] {
        if u64::from_str_radix(field(key)?.trim(), 16).ok()? != 0 {
            return None;
        }
    }
    Some(uid)
}

enum Display {
    X11 {
        name: OsString,
        authority: Option<OsString>,
    },
    Wayland(PathBuf),
}

fn x_display(value: &[u8]) -> bool {
    let value = value.strip_prefix(b"unix/").unwrap_or(value);
    let Some(number) = value.strip_prefix(b":") else {
        return false;
    };
    let mut parts = number.split(|x| *x == b'.');
    let valid = |d: &[u8]| !d.is_empty() && d.len() <= 5 && d.iter().all(u8::is_ascii_digit);
    parts.next().is_some_and(valid) && parts.next().is_none_or(valid) && parts.next().is_none()
}

fn wayland_name(value: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn private_dir(meta: &fs::Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o777 == 0o700
}

fn display(uid: u32) -> Option<Display> {
    use std::env::var_os;
    match var_os("XDG_SESSION_TYPE").as_deref().map(OsStr::as_bytes) {
        Some(b"wayland") => {
            let name = var_os("WAYLAND_DISPLAY")?;
            if !wayland_name(name.as_bytes()) {
                return None;
            }
            let runtime = PathBuf::from(var_os("XDG_RUNTIME_DIR")?);
            if !runtime.is_absolute()
                || runtime.canonicalize().ok()? != runtime
                || !private_dir(&fs::symlink_metadata(&runtime).ok()?, uid)
            {
                return None;
            }
            let socket = runtime.join(name);
            let meta = fs::symlink_metadata(&socket).ok()?;
            (meta.file_type().is_socket() && meta.uid() == uid).then_some(Display::Wayland(socket))
        }
        Some(b"x11") | Some(b"unspecified") | None => {
            let name = var_os("DISPLAY")?;
            if !x_display(name.as_bytes()) {
                return None;
            }
            let authority = var_os("XAUTHORITY")
                .or_else(|| {
                    let p = PathBuf::from(var_os("HOME")?).join(".Xauthority");
                    p.is_file().then_some(p.into_os_string())
                })
                .filter(|p| Path::new(p).is_absolute());
            Some(Display::X11 { name, authority })
        }
        _ => None,
    }
}

fn no_enterprise_policies() -> bool {
    // Managed/recommended JSON can force browser privileges, proxy, extensions
    // or downloads. Refuse rather than work around administrator controls.
    // Probe only presence; never read policy contents.
    for dir in ["/etc", "/etc/chromium", "/etc/chromium/policies"] {
        match fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && protected(&m) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && dir != "/etc" => return true,
            _ => return false,
        }
    }
    ["managed", "recommended"].iter().all(|d| {
        let path = PathBuf::from("/etc/chromium/policies").join(d);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() && protected(&m) => {
                fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            _ => false,
        }
    })
}

fn environment() -> Option<(u32, &'static Path, Display)> {
    if !no_enterprise_policies() {
        return None;
    }
    let uid = unprivileged(&fs::read_to_string("/proc/self/status").ok()?)?;
    let display = display(uid)?;
    let executable = SYSTEM_BINARIES
        .iter()
        .map(Path::new)
        .find(|p| trusted_binary(p))?;
    Some((uid, executable, display))
}

/// Probe does not start a child, connect to a browser, or read profile data.
pub(crate) fn available() -> bool {
    environment().is_some()
}

struct Profile {
    dir: PathBuf,
    uid: u32,
    dev: u64,
    ino: u64,
    // If even SIGKILL could not be reaped by the deadline, leave only this
    // mode-0700 directory intact until the owned child finally goes away.
    recoverable: bool,
}

impl Profile {
    fn create(uid: u32) -> io::Result<Self> {
        let tmp = fs::symlink_metadata("/tmp")?;
        if !tmp.is_dir()
            || !((tmp.uid() == 0 && (tmp.mode() & 0o022 == 0 || tmp.mode() & 0o1000 != 0))
                || (tmp.uid() == uid && tmp.mode() & 0o022 == 0))
        {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        // mkdtemp atomically creates a new, random, mode 0700 directory.
        let mut template = *b"/tmp/skyfade-browser-XXXXXXXXXXXX\0";
        let result = unsafe { mkdtemp(template.as_mut_ptr().cast()) };
        if result.is_null() {
            return Err(io::Error::last_os_error());
        }
        let dir = PathBuf::from(OsString::from_vec(
            unsafe { CStr::from_ptr(result) }.to_bytes().to_vec(),
        ));
        let meta = fs::symlink_metadata(&dir)?;
        let profile = Self {
            dir,
            uid,
            dev: meta.dev(),
            ino: meta.ino(),
            recoverable: true,
        };
        fs::set_permissions(&profile.dir, fs::Permissions::from_mode(0o700))?;
        for component in [
            "profile",
            "profile/Default",
            "home",
            "runtime",
            "cache",
            "config",
            "data",
            "state",
            "tmp",
            "downloads",
            "empty-path",
        ] {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(profile.dir.join(component))?;
        }
        // A separate browser profile must never import credentials or use the
        // main user's download directory. Portable CDP denies downloads before
        // allowing any navigation as a second independent policy.
        let mut preferences = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(profile.dir.join("profile/Default/Preferences"))?;
        let downloads = profile.dir.join("downloads");
        write!(
            preferences,
            "{{\"signin\":{{\"allowed\":false}},\"credentials_enable_service\":false,\
             \"autofill\":{{\"profile_enabled\":false,\"credit_card_enabled\":false}},\
             \"profile\":{{\"password_manager_enabled\":false,\
             \"default_content_setting_values\":{{\"notifications\":2,\"geolocation\":2,\
             \"media_stream_mic\":2,\"media_stream_camera\":2,\"automatic_downloads\":2,\"popups\":2}}}},\
             \"download\":{{\"default_directory\":\"{}\",\"prompt_for_download\":false}}}}",
            // The directory is generated from a fixed ASCII template.
            downloads.display()
        )?;
        Ok(profile)
    }

    fn same(&self) -> bool {
        fs::symlink_metadata(&self.dir)
            .is_ok_and(|m| private_dir(&m, self.uid) && m.dev() == self.dev && m.ino() == self.ino)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        if self.recoverable && self.same() {
            // std's Unix remove_dir_all does not follow directory symlinks.
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

const FLAGS: &[&str] = &[
    "--remote-debugging-pipe",
    "--enable-automation",
    "--new-window",
    "--class=skyfade-browser",
    "--window-size=1280,800",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-search-engine-choice-screen",
    "--disable-background-networking",
    "--disable-background-mode",
    "--disable-component-update",
    "--disable-crash-reporter",
    "--disable-breakpad",
    "--disable-default-apps",
    "--disable-domain-reliability",
    "--disable-features=AutofillServerCommunication,MediaRouter,OptimizationHints,SigninIntercept",
    "--disable-sync",
    "--disable-extensions",
    "--password-store=basic",
    "--no-proxy-server",
    "--disk-cache-size=10485760",
];

fn browser_command(executable: &Path, display: Display, profile: &Profile) -> Command {
    let denied_bus = format!(
        "unix:path={}/runtime/no-system-session-bus",
        profile.dir.display()
    );
    let mut command = Command::new(executable);
    command
        .args(FLAGS)
        .arg(format!("--user-data-dir={}/profile", profile.dir.display()))
        .arg("about:blank")
        .env_clear()
        .env("HOME", profile.dir.join("home"))
        .env("PATH", profile.dir.join("empty-path"))
        .env("TMPDIR", profile.dir.join("tmp"))
        .env("XDG_RUNTIME_DIR", profile.dir.join("runtime"))
        .env("XDG_CACHE_HOME", profile.dir.join("cache"))
        .env("XDG_CONFIG_HOME", profile.dir.join("config"))
        .env("XDG_DATA_HOME", profile.dir.join("data"))
        .env("XDG_STATE_HOME", profile.dir.join("state"))
        .env("DBUS_SESSION_BUS_ADDRESS", &denied_bus)
        .env("DBUS_SYSTEM_BUS_ADDRESS", &denied_bus)
        .env("GIO_USE_VFS", "local")
        .current_dir(&profile.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match display {
        Display::X11 { name, authority } => {
            command
                .arg("--ozone-platform=x11")
                .env("DISPLAY", name)
                .env("GDK_BACKEND", "x11")
                .env("XDG_SESSION_TYPE", "x11");
            if let Some(authority) = authority {
                command.env("XAUTHORITY", authority);
            }
        }
        Display::Wayland(socket) => {
            command
                .arg("--ozone-platform=wayland")
                .env("WAYLAND_DISPLAY", socket)
                .env("GDK_BACKEND", "wayland")
                .env("XDG_SESSION_TYPE", "wayland");
        }
    }
    for key in ["LANG", "LC_ALL", "LC_CTYPE", "LC_MESSAGES"] {
        if let Some(value) = std::env::var_os(key).filter(|v| {
            v.as_bytes().len() <= 64
                && v.as_bytes()
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'@'))
        }) {
            command.env(key, value);
        }
    }
    command
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut ends = [-1; 2];
    let rc = unsafe { pipe2(ends.as_mut_ptr(), O_CLOEXEC) };
    if rc == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful pipe2 returns two new owned descriptors.
    Ok(unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) })
}

fn duplicate_child_fd(fd: &OwnedFd) -> io::Result<OwnedFd> {
    // Relocate BOTH source descriptors away from 3/4 so dup2 never aliases.
    let duplicate = unsafe { fcntl(fd.as_raw_fd(), F_DUPFD_CLOEXEC, 10 as c_int) };
    if duplicate == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(duplicate) })
}

fn parent_nonblocking(fd: OwnedFd) -> io::Result<File> {
    let flags = unsafe { fcntl(fd.as_raw_fd(), F_GETFL) };
    if flags == -1 || unsafe { fcntl(fd.as_raw_fd(), F_SETFL, flags | O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd.into())
}

fn before_exec(command: &mut Command, requests: OwnedFd, replies: OwnedFd) -> io::Result<()> {
    let request_src = duplicate_child_fd(&requests)?;
    let reply_src = duplicate_child_fd(&replies)?;
    let parent = std::process::id() as c_int;
    // SAFETY: owned descriptors stay live until after spawn. The pre-exec
    // hook calls only direct Linux process/FD syscalls and reports errno.
    unsafe {
        command.pre_exec(move || {
            // Retain original pipe descriptors through spawn so the standard
            // library's child error-report pipe cannot reuse Chrome fd 3/4.
            let _reservation = (&requests, &replies);
            let result = setsid();
            let mut caps = CapHeader {
                version: 0x2008_0522,
                pid: 0,
            };
            let empty = [CapData {
                effective: 0,
                permitted: 0,
                inheritable: 0,
            }; 2];
            if result == -1
                || capset(&mut caps, empty.as_ptr()) == -1
                || prctl(
                    PR_SET_PDEATHSIG,
                    SIGTERM as c_ulong,
                    0 as c_ulong,
                    0 as c_ulong,
                    0 as c_ulong,
                ) == -1
                || getppid() != parent
                || prctl(
                    PR_SET_NO_NEW_PRIVS,
                    1 as c_ulong,
                    0 as c_ulong,
                    0 as c_ulong,
                    0 as c_ulong,
                ) == -1
                || dup2(request_src.as_raw_fd(), 3) == -1
                || dup2(reply_src.as_raw_fd(), 4) == -1
                || close_range(5, c_uint::MAX, CLOSE_RANGE_CLOEXEC) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

struct Slot;
impl Slot {
    fn acquire() -> Option<Self> {
        ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}
static ACTIVE: AtomicBool = AtomicBool::new(false);
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct Framer {
    data: Vec<u8>,
    scanned: usize,
}

impl Framer {
    fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(nul) = self.data[self.scanned..].iter().position(|b| *b == 0) else {
            if self.data.len() > MAX_FRAME {
                return Err(SIZE.into());
            }
            self.scanned = self.data.len();
            return Ok(None);
        };
        let total = self.scanned + nul;
        if total == 0 || total > MAX_FRAME {
            return Err(SIZE.into());
        }
        let remaining = self.data.split_off(total + 1);
        let mut next = std::mem::replace(&mut self.data, remaining);
        next.pop();
        self.scanned = 0;
        Ok(Some(next))
    }
}

pub(crate) struct PipeTransport {
    slot: Option<Slot>,
    child: Option<Child>,
    profile: Option<Profile>,
    requests: Option<File>,
    replies: Option<File>,
    framer: Framer,
    poisoned: bool,
}

/// Called only on the confirmed foreground browser worker. The worker must
/// retain ownership of this session until stop/drop.
pub(crate) fn launch(cancel: &AtomicBool) -> Result<PipeTransport, String> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let (uid, executable, display) = environment().ok_or(BLOCKED)?;
    let slot = Slot::acquire().ok_or("Изолированный браузер уже открыт.")?;
    let profile = Profile::create(uid).map_err(|_| LAUNCH)?;
    let (child_in, parent_out) = pipe().map_err(|_| LAUNCH)?;
    let (parent_in, child_out) = pipe().map_err(|_| LAUNCH)?;
    let requests = parent_nonblocking(parent_out).map_err(|_| LAUNCH)?;
    let replies = parent_nonblocking(parent_in).map_err(|_| LAUNCH)?;
    let mut command = browser_command(executable, display, &profile);
    before_exec(&mut command, child_in, child_out).map_err(|_| LAUNCH)?;
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let child = command.spawn().map_err(|_| LAUNCH)?;
    // Close the parent copies of the pre-exec hook's child-side descriptors.
    drop(command);
    let mut pipe = PipeTransport {
        slot: Some(slot),
        child: Some(child),
        profile: Some(profile),
        requests: Some(requests),
        replies: Some(replies),
        framer: Framer::default(),
        poisoned: false,
    };
    if cancel.load(Ordering::Acquire) {
        pipe.stop();
        return Err(CANCELLED.into());
    }
    Ok(pipe)
}

fn check(deadline: Instant, cancel: &AtomicBool) -> Result<Duration, String> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let now = Instant::now();
    if now >= deadline {
        return Err(TIMEOUT.into());
    }
    Ok((deadline - now).min(WAIT_TICK))
}

fn wait(fd: RawFd, events: i16, deadline: Instant, cancel: &AtomicBool) -> Result<(), String> {
    loop {
        let budget = check(deadline, cancel)?;
        let millis = budget.as_millis().max(1) as c_int;
        let mut p = PollFd {
            fd,
            events,
            revents: 0,
        };
        let status = unsafe { poll(&mut p, 1, millis) };
        if status == -1 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if status == -1 || p.revents & POLLNVAL != 0 {
            return Err(CHANNEL.into());
        }
        if p.revents & events != 0 {
            check(deadline, cancel)?;
            return Ok(());
        }
        if let POLLOUT = events {
            if p.revents & (POLLERR | POLLHUP) != 0 {
                return Err(CHANNEL.into());
            }
        } else if p.revents & (POLLERR | POLLHUP) != 0 {
            // Reader still attempts the final read after an owned child exits.
            check(deadline, cancel)?;
            return Ok(());
        }
    }
}

impl PipeTransport {
    fn send_inner(
        &mut self,
        request: &[u8],
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if request.is_empty() || request.len() > MAX_COMMAND || request.contains(&0) {
            return Err(SIZE.into());
        }
        let write = self.requests.as_mut().ok_or(CHANNEL)?;
        let mut payload = Vec::with_capacity(request.len() + 1);
        payload.extend_from_slice(request);
        payload.push(0);
        let mut remaining = payload.as_slice();
        while !remaining.is_empty() {
            wait(write.as_raw_fd(), POLLOUT, deadline, cancel)?;
            match write.write(remaining) {
                Ok(0) => return Err(CHANNEL.into()),
                Ok(sent) => remaining = &remaining[sent..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err(CHANNEL.into()),
            }
        }
        check(deadline, cancel)?;
        Ok(())
    }

    fn recv_inner(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let read = self.replies.as_mut().ok_or(CHANNEL)?;
        let mut chunk = [0; 8192];
        loop {
            check(deadline, cancel)?;
            if let Some(frame) = self.framer.next()? {
                return Ok(frame);
            }
            wait(read.as_raw_fd(), POLLIN, deadline, cancel)?;
            match read.read(&mut chunk) {
                Ok(0) => return Err(CHANNEL.into()),
                Ok(len) => self.framer.data.extend_from_slice(&chunk[..len]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err(CHANNEL.into()),
            }
        }
    }
}

impl Transport for PipeTransport {
    fn send(
        &mut self,
        request: &[u8],
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if self.poisoned {
            return Err(CHANNEL.into());
        }
        let result = self.send_inner(request, deadline.min(Instant::now() + MAX_WAIT), cancel);
        self.poisoned |= result.is_err();
        result
    }

    fn recv(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        if self.poisoned {
            return Err(CHANNEL.into());
        }
        let result = self.recv_inner(deadline.min(Instant::now() + MAX_WAIT), cancel);
        self.poisoned |= result.is_err();
        result
    }

    fn stop(&mut self) {
        self.poisoned = true;
        self.requests = None;
        self.replies = None;
        self.framer = Framer::default();
        let Some(mut child) = self.child.take() else {
            return;
        };
        let owned_group = -(child.id() as c_int);
        // File descriptors are closed first. Chromium can exit gracefully.
        // Before reaping the leader, signal its private, newly created session
        // group. Its PID cannot be reused until we reap it; no unrelated
        // process can join the browser's separate session.
        thread::sleep(Duration::from_millis(100));
        let _ = unsafe { kill(owned_group, SIGTERM) };
        thread::sleep(Duration::from_millis(100));
        let _ = unsafe { kill(owned_group, SIGKILL) };
        let deadline = Instant::now() + Duration::from_millis(400);
        loop {
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.profile = None;
                self.slot = None;
                return;
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        // SIGKILL may be pending on a kernel-stuck process. Do not block UI
        // teardown indefinitely, reuse its profile, or touch another browser.
        // If a reaper cannot be created, retain this private dir.
        let Some(mut profile) = self.profile.take() else {
            return;
        };
        let slot = self.slot.take();
        profile.recoverable = false;
        let _ = thread::Builder::new()
            .name("skyfade-browser-reaper".into())
            .spawn(move || {
                if child.wait().is_ok() {
                    profile.recoverable = true;
                }
                drop(profile);
                drop(slot);
            });
    }
}

impl Drop for PipeTransport {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn system_elf_only_and_browser_flags_never_disable_sandbox() {
        // /usr/bin/env itself can be trusted root-owned ELF; it must never be
        // consulted by environment(), which uses ONLY SYSTEM_BINARIES.
        assert_eq!(SYSTEM_BINARIES, ["/usr/lib/chromium/chromium"]);
        assert!(FLAGS.contains(&"--remote-debugging-pipe"));
        assert!(!FLAGS.iter().any(|s| {
            s.contains("port=")
                || s.contains("no-sandbox")
                || s.contains("disable-web-security")
                || s.contains("ignore-certificate")
                || s.contains("disable-setuid-sandbox")
                || s.contains("proxy-server=")
        }));
    }

    #[test]
    fn denied_second_acquisition_never_releases_the_first_session() {
        let session = Slot::acquire().unwrap();
        assert!(Slot::acquire().is_none());
        assert!(Slot::acquire().is_none());
        drop(session);
        assert!(Slot::acquire().is_some());
    }

    #[test]
    fn uid_must_be_unprivileged_and_all_ids_must_match() {
        let safe = "Uid:\t1000\t1000\t1000\t1000\nGid:\t1000\t1000\t1000\t1000\n\
                    CapInh:\t0000000\nCapPrm:\t0000000\nCapEff:\t0000000\nCapAmb:\t0000000\n";
        assert_eq!(unprivileged(safe), Some(1000));
        assert_eq!(
            unprivileged(&safe.replace("CapInh:\t0000000", "CapInh:\t800000000")),
            Some(1000)
        );
        assert_eq!(unprivileged(&safe.replacen("1000", "0", 1)), None);
        assert_eq!(unprivileged(&safe.replacen("1000", "1001", 1)), None);
        assert_eq!(
            unprivileged(&safe.replace("CapEff:\t0000000", "CapEff:\t1")),
            None
        );
        assert_eq!(unprivileged(&safe.replace("CapAmb:\t0000000", "")), None);
    }

    #[test]
    fn display_is_local_and_no_remote_path_expansion() {
        for s in [b":0".as_slice(), b":129.0", b"unix/:0.0"] {
            assert!(x_display(s));
        }
        for s in [
            b"localhost:10".as_slice(),
            b"remote:0",
            b"unix:0",
            b":0.0.0",
            b":0\n",
        ] {
            assert!(!x_display(s));
        }
        assert!(wayland_name(b"wayland-0"));
        assert!(!wayland_name(b"../wayland-0"));
        assert!(!wayland_name(b"/run/user/1000/wayland-0"));
    }

    #[test]
    fn framing_handles_partial_and_multiple_frames_and_bounded_unterminated_data() {
        let mut rx = Framer::default();
        rx.data.extend(b"{\"a\":");
        assert_eq!(rx.next().unwrap(), None);
        rx.data.extend(b"1}\0{\"b\":2}\0x");
        assert_eq!(rx.next().unwrap().unwrap(), br#"{"a":1}"#);
        assert_eq!(rx.next().unwrap().unwrap(), br#"{"b":2}"#);
        assert_eq!(rx.next().unwrap(), None);
        rx.data.resize(MAX_FRAME + 1, b'X');
        assert!(rx.next().is_err());
    }

    #[test]
    fn idle_transport_checks_cancellation_without_unbounded_blocking() {
        let (reader, _writer) = pipe().unwrap();
        let reader = parent_nonblocking(reader).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let state = cancel.clone();
        let setter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            state.store(true, Ordering::Release);
        });
        let start = Instant::now();
        assert_eq!(
            wait(
                reader.as_raw_fd(),
                POLLIN,
                start + Duration::from_secs(5),
                &cancel
            ),
            Err(CANCELLED.into())
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        setter.join().unwrap();
    }

    #[test]
    fn end_of_pipe_distinguishes_final_frame_and_writes_never_block() {
        let (reader, writer) = pipe().unwrap();
        let mut writer = parent_nonblocking(writer).unwrap();
        let mut reader = parent_nonblocking(reader).unwrap();
        writer.write_all(b"{}\0").unwrap();
        drop(writer);
        let cancel = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(1);
        wait(reader.as_raw_fd(), POLLIN, deadline, &cancel).unwrap();
        let mut data = [0u8; 3];
        reader.read_exact(&mut data).unwrap();
        assert_eq!(data, *b"{}\0");
        wait(reader.as_raw_fd(), POLLIN, deadline, &cancel).unwrap();
        assert_eq!(reader.read(&mut data).unwrap(), 0);

        let (reader, writer) = pipe().unwrap();
        let mut writer = parent_nonblocking(writer).unwrap();
        let payload = vec![b'X'; MAX_COMMAND];
        loop {
            match writer.write(&payload) {
                Ok(n) => assert!(n > 0),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        let start = Instant::now();
        assert_eq!(
            wait(writer.as_raw_fd(), POLLOUT, start + WAIT_TICK, &cancel),
            Err(TIMEOUT.into())
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(reader);
        assert_eq!(
            wait(
                writer.as_raw_fd(),
                POLLOUT,
                Instant::now() + WAIT_TICK,
                &cancel
            ),
            Err(CHANNEL.into())
        );
    }
}
