//! Native Win32 backend. No desktop DC, global input, focus stealing or hooks.
//! Only the editor's approved child receives a bounded, synchronous message.
//! All checks below are in addition to the UI's one-shot approval.
#[cfg(all(target_os = "windows", feature = "gui"))]
pub(crate) use native::{activate_app_window, app_window, capture_live, check_agent_desktop};
#[cfg(target_os = "windows")]
pub use native::{capture, execute, inspect, list_targets};
#[cfg(all(target_os = "windows", feature = "gui"))]
pub(crate) use native::{control_available, control_open};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const FIXTURE_CLASS: &str = "OknoFixtureV1";
const NOTEPAD_FAMILY: &str = "Microsoft.WindowsNotepad_8wekyb3d8bbwe";
const INPUT_ID: i32 = 401;
const BUTTON_ID: i32 = 402;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum App {
    Fixture,
    Notepad,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Control {
    Editor,
    Counter,
}

// Window class and desktop identifiers are ASCII. Never fold a different
// Unicode code unit into an ASCII identifier by truncating its high byte.
fn ascii_name_is(units: &[u16], expected: &[u8]) -> bool {
    units.len() == expected.len()
        && units
            .iter()
            .zip(expected)
            .all(|(&c, b)| u8::try_from(c).is_ok_and(|c| c.eq_ignore_ascii_case(b)))
}

// QueryFullProcessImageNameW returns a DOS path. Reject relative names, UNC
// shares and device/alternate-stream syntax rather than resolving anything
// on the filesystem. The loader may spell the same long local path with \\?\.
fn local_path(path: &str) -> Option<&str> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    if !matches!(path.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic()) {
        return None;
    }
    let rest = &path[3..];
    if rest.contains(['/', ':', '\0'])
        || rest
            .split('\\')
            .any(|p| p.is_empty() || p.ends_with(['.', ' ']))
    {
        return None;
    }
    Some(path)
}

#[cfg(any(all(target_os = "windows", feature = "gui"), test))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SystemBinary {
    Files,
    Calculator,
}

#[cfg(any(all(target_os = "windows", feature = "gui"), test))]
fn checked_launch_dir(dir: &str) -> Option<&str> {
    let path = local_path(dir)?;
    if path.contains(['"', '<', '>', '|', '?', '*', ';', '\r', '\n'])
        || path.encode_utf16().count() > 239
    {
        return None;
    }
    Some(path)
}

#[cfg(any(all(target_os = "windows", feature = "gui"), test))]
fn fixed_launch_path(binary: SystemBinary, system_dir: &str, windows_dir: &str) -> Option<String> {
    let windows = checked_launch_dir(windows_dir)?;
    let system = checked_launch_dir(system_dir)?;
    let (parent, leaf) = system.rsplit_once('\\')?;
    if !leaf.eq_ignore_ascii_case("System32") || !parent.eq_ignore_ascii_case(windows) {
        return None;
    }
    Some(match binary {
        SystemBinary::Files => format!(r"{windows}\explorer.exe"),
        SystemBinary::Calculator => format!(r"{system}\calc.exe"),
    })
}

#[cfg(any(all(target_os = "windows", feature = "gui"), test))]
fn launch_environment(system_dir: &str, windows_dir: &str) -> Vec<u16> {
    // All values are kernel-derived, validated absolute system directories.
    // Sorted, double NUL-terminated Unicode block. No caller PATH, API keys,
    // COMSPEC, startup settings or virtual environment are inherited.
    let mut env = Vec::new();
    for row in [
        format!("Path={system_dir};{windows_dir}"),
        format!("SystemDrive={}", &windows_dir[..2]),
        format!("SystemRoot={windows_dir}"),
        format!("windir={windows_dir}"),
    ] {
        env.extend(row.encode_utf16().chain([0]));
    }
    env.push(0);
    env
}

#[cfg(any(all(target_os = "windows", feature = "gui"), test))]
fn launch_argv0(path: &str) -> Vec<u16> {
    // lpApplicationName fixes the image; this buffer contains argv[0] only.
    // Quoting solely our already-validated path permits spaces in Windows.
    format!("\"{path}\"").encode_utf16().chain([0]).collect()
}

// These decisions are testable on Linux too. Inputs come from Win32 process
// handles and class metadata, never a path supplied in a proposal or a title.
fn approved_app(
    class: &str,
    exe: &str,
    own_exe: &str,
    system_dir: &str,
    windows_dir: &str,
    package: Option<&str>,
) -> Option<App> {
    let (parent, name) = local_path(exe)?.rsplit_once('\\')?;
    if class == FIXTURE_CLASS
        && name.eq_ignore_ascii_case("okno-fixture.exe")
        && package.is_none()
        && parent.eq_ignore_ascii_case(local_path(own_exe)?.rsplit_once('\\')?.0)
    {
        return Some(App::Fixture);
    }
    if class.eq_ignore_ascii_case("Notepad")
        && name.eq_ignore_ascii_case("notepad.exe")
        && match package {
            None => {
                parent.eq_ignore_ascii_case(local_path(system_dir)?)
                    || parent.eq_ignore_ascii_case(local_path(windows_dir)?)
            }
            Some(family) => family == NOTEPAD_FAMILY,
        }
    {
        return Some(App::Notepad);
    }
    None
}

fn approved_control(
    app: App,
    class: &str,
    id: i32,
    multiline: bool,
    restricted: bool,
) -> Option<Control> {
    match app {
        App::Fixture if class.eq_ignore_ascii_case("Button") && id == BUTTON_ID => {
            Some(Control::Counter)
        }
        App::Fixture if !restricted && class.eq_ignore_ascii_case("Edit") && id == INPUT_ID => {
            Some(Control::Editor)
        }
        App::Notepad
            if !restricted
                && multiline
                && ["Edit", "RichEditD2DPT", "RichEdit20W", "RICHEDIT50W"]
                    .iter()
                    .any(|allowed| class.eq_ignore_ascii_case(allowed)) =>
        {
            Some(Control::Editor)
        }
        _ => None,
    }
}

// WM_LBUTTON* has signed 16-bit client coordinates. Never wrap a failed
// translation, negative point, or point on the non-client area into a click.
fn packed_point(x: i32, y: i32, width: i32, height: i32) -> Option<isize> {
    let valid = |p, size| (0..size).contains(&p) && p <= i16::MAX as i32;
    (valid(x, width) && valid(y, height)).then_some(x as isize | ((y as isize) << 16))
}

fn convert_dib(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (source, trailing) = bytes.as_chunks::<4>();
    if source.is_empty() || !trailing.is_empty() {
        return Err("Повреждённый снимок.".into());
    }
    // GDI's BGRX high byte is undefined. A fully solid render (including
    // black/transparent protected content) is not a usable action preview.
    if source.iter().all(|p| p[..3] == bytes[..3]) {
        return Err("Приложение не отдало изображение окна.".into());
    }
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes.len())
        .map_err(|_| "Недостаточно памяти для снимка. Уменьшите окно.")?;
    rgba.resize(bytes.len(), 0);
    for (src, dst) in source.iter().zip(rgba.as_chunks_mut::<4>().0) {
        // B G R X -> 0x00BBGGRR -> R G B FF. No aligned pointer cast
        // and no second pass over a full-size copy to swap the channels.
        *dst = ((u32::from_be_bytes(*src) >> 8) | 0xff00_0000).to_le_bytes();
    }
    Ok(rgba)
}

// PrintWindow is a synchronous cross-process operation without a native
// timeout. Permit just one outstanding capture, including after an abandoned
// request. A stalled worker owns all its resources and never performs input.
const TIMED_OUT: &str = "Окно не отвечает. Снимок отменён.";
const BUSY: &str = "Ещё ждём предыдущий снимок.";
struct CaptureLease(&'static AtomicBool);
impl Drop for CaptureLease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

type CaptureStop<'a> = dyn Fn() -> Result<(), String> + 'a;

fn capture_checkpoint(cancel: Option<&CaptureStop<'_>>, deadline: Instant) -> Result<(), String> {
    if let Some(check) = cancel {
        check()?;
    }
    if Instant::now() >= deadline {
        return Err(TIMED_OUT.into());
    }
    Ok(())
}

fn bounded_capture<T: Send + 'static>(
    gate: &'static AtomicBool,
    budget: Duration,
    job: impl FnOnce(Instant) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    bounded_capture_with_stop(gate, budget, None, job)
}

fn bounded_capture_with_stop<T: Send + 'static>(
    gate: &'static AtomicBool,
    budget: Duration,
    cancel: Option<&CaptureStop<'_>>,
    job: impl FnOnce(Instant) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let deadline = Instant::now().checked_add(budget).ok_or(TIMED_OUT)?;
    capture_checkpoint(cancel, deadline)?;
    gate.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| BUSY)?;
    let lease = CaptureLease(gate);
    let (send, receive) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("okno-print".into())
        .spawn(move || {
            // The native job checks the deadline and (for live) cancellation
            // again on entry and immediately before the OS call.
            let result = job(deadline);
            drop(lease);
            let _ = send.send(result);
        })
        .map_err(|_| "Не удалось запустить снимок.")?;
    loop {
        capture_checkpoint(cancel, deadline)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        // Manual waits only once; live cancellation is noticed even if an
        // unresponsive target is holding the native worker indefinitely.
        let slice = if cancel.is_some() {
            remaining.min(Duration::from_millis(16))
        } else {
            remaining
        };
        match receive.recv_timeout(slice) {
            Ok(result) => {
                capture_checkpoint(cancel, deadline)?;
                return result;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(TIMED_OUT.into()),
        }
    }
}

fn capture_app_allowed(app: App, live: bool) -> Result<(), String> {
    if live && app != App::Notepad {
        Err("Для просмотра выберите обычное окно Блокнота.".into())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use crate::{
        core::{check_action, check_target},
        types::{Action, Frame, Target},
    };
    use std::{
        ffi::c_void,
        mem::{size_of, size_of_val},
        ptr::{addr_of_mut, null_mut},
        slice,
    };
    use windows_sys::{
        core::BOOL,
        Win32::{
            Foundation::*,
            Graphics::{
                Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
                Gdi::*,
            },
            Security::*,
            Storage::{
                Packaging::Appx::GetPackageFamilyName,
                Xps::{PrintWindow, PW_CLIENTONLY},
            },
            System::{
                LibraryLoader::GetModuleFileNameW,
                StationsAndDesktops::*,
                SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW},
                Threading::*,
            },
            UI::{
                Controls::{EM_GETPASSWORDCHAR, EM_GETSEL, EM_REPLACESEL},
                HiDpi::*,
                Input::KeyboardAndMouse::*,
                WindowsAndMessaging::*,
            },
        },
    };

    const UNAVAILABLE: &str = "Доступны только обычный Блокнот и тестовое окно из папки skyfade.";
    const DESKTOP: &str = "Нужен разблокированный рабочий стол Windows без повышения прав.";
    const CHANGED: &str = "Окно изменилось или закрыто. Обновите снимок.";
    const FOCUS: &str = "Переключитесь в выбранное окно, закройте меню и отпустите клавиши.";
    const CONTROL: &str = "Выберите обычное поле документа или кнопку тестового окна.";
    const COORDINATES: &str = "Не удалось точно сопоставить точку. Переместите редактор на основной экран и обновите снимок.";
    const PROTECTED: &str = "Windows не подтвердила доступ к снимку этого окна.";
    const NATIVE_FAILED: &str =
        "Окно не подтвердило действие. Сначала проверьте результат вручную.";

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: this wrapper owns only successfully opened process/token handles.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct DpiGuard(DPI_AWARENESS_CONTEXT);
    impl DpiGuard {
        fn enter() -> Result<Self, String> {
            Self::set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        }

        fn set(context: DPI_AWARENESS_CONTEXT) -> Result<Self, String> {
            // SAFETY: only known constants and the verified control's DPI
            // context are used. The return value belongs to this thread.
            let previous = unsafe { SetThreadDpiAwarenessContext(context) };
            if previous.is_null() {
                return Err("Для точных координат нужна Windows 10 1703 или новее.".into());
            }
            Ok(Self(previous))
        }

        fn child_space(child: HWND, point: &mut POINT) -> Result<Option<Self>, String> {
            // SAFETY: hit testing above this step uses physical screen pixels.
            // WM_LBUTTON* is sent directly, so a system-DPI/legacy editor on
            // a differently scaled monitor may instead need logical coordinates.
            // Only proceed if the selected pixel round-trips exactly.
            unsafe {
                let awareness = GetWindowDpiAwarenessContext(child);
                match GetAwarenessFromDpiAwarenessContext(awareness) {
                    DPI_AWARENESS_PER_MONITOR_AWARE => Ok(None),
                    DPI_AWARENESS_SYSTEM_AWARE | DPI_AWARENESS_UNAWARE => {
                        let physical = *point;
                        if PhysicalToLogicalPointForPerMonitorDPI(child, point) == 0 {
                            return Err(COORDINATES.into());
                        }
                        let mut check = *point;
                        if LogicalToPhysicalPointForPerMonitorDPI(child, &mut check) == 0
                            || (check.x, check.y) != (physical.x, physical.y)
                        {
                            return Err(COORDINATES.into());
                        }
                        Self::set(awareness).map(Some)
                    }
                    _ => Err(COORDINATES.into()),
                }
            }
        }
    }
    impl Drop for DpiGuard {
        fn drop(&mut self) {
            // SAFETY: the guard stays on the thread that obtained this context.
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }

    fn default_desktop(desktop: HDESK) -> bool {
        let mut name = [0u16; 64];
        let mut used = 0;
        // SAFETY: only the bounded local array is written. A thread desktop
        // is borrowed, not owned; the separately opened input desktop is closed below.
        let ok = unsafe {
            GetUserObjectInformationW(
                desktop,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                size_of_val(&name) as u32,
                &mut used,
            )
        };
        ok != 0
            && name
                .split(|&v| v == 0)
                .next()
                .is_some_and(|s| ascii_name_is(s, b"default"))
    }

    #[cfg(feature = "gui")]
    pub(crate) fn check_agent_desktop() -> Result<(), String> {
        desktop_check()?;
        // SAFETY: query only our process token.
        identity(unsafe { GetCurrentProcess() }).map(|_| ())
    }

    fn desktop_check() -> Result<(), String> {
        // SAFETY: read-only access. Never switch desktops or change OS permissions.
        unsafe {
            let input = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
            if input.is_null() {
                return Err(DESKTOP.into());
            }
            let valid =
                default_desktop(input) && default_desktop(GetThreadDesktop(GetCurrentThreadId()));
            CloseDesktop(input);
            if !valid {
                return Err(DESKTOP.into());
            }
        }
        Ok(())
    }

    // The logon LUID is stricter than matching a username and also excludes
    // sessions started with different credentials on the same station.
    #[derive(PartialEq, Eq)]
    struct Identity {
        session: u32,
        auth: (i32, u32),
    }

    fn identity(process: HANDLE) -> Result<Identity, String> {
        let mut raw = null_mut();
        // SAFETY: process is either an owned query handle or GetCurrentProcess().
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) } == 0 {
            return Err(DESKTOP.into());
        }
        let token = Handle(raw);
        macro_rules! info {
            ($kind:expr, $ty:ty) => {{
                let mut value = <$ty>::default();
                let mut used = 0;
                let size = size_of::<$ty>() as u32;
                // SAFETY: each concrete class below uses the matching integer or
                // POD structure with a fixed size, checked again after the call.
                if unsafe {
                    GetTokenInformation(token.0, $kind, addr_of_mut!(value).cast(), size, &mut used)
                } == 0
                    || used != size
                {
                    return Err(DESKTOP.into());
                }
                value
            }};
        }
        if info!(TokenElevation, TOKEN_ELEVATION).TokenIsElevated != 0
            || info!(TokenUIAccess, u32) != 0
        {
            return Err(DESKTOP.into());
        }
        let session = info!(TokenSessionId, u32);
        let auth = info!(TokenStatistics, TOKEN_STATISTICS).AuthenticationId;
        if session == 0 {
            return Err(DESKTOP.into());
        }
        Ok(Identity {
            session,
            auth: (auth.HighPart, auth.LowPart),
        })
    }

    fn read_name(call: impl Fn(*mut u16, u32) -> u32) -> Result<String, String> {
        let query = |buf: &mut [u16]| {
            let n = call(buf.as_mut_ptr(), buf.len() as u32) as usize;
            if n == 0 || n >= buf.len() || buf[..n].contains(&0) {
                return None;
            }
            String::from_utf16(&buf[..n]).ok()
        };
        // All ordinary installs fit a small stack buffer. Allocate for very
        // long modern Windows paths only if the first query didn't fit.
        query(&mut [0u16; 512])
            .or_else(|| query(&mut vec![0u16; 32768]))
            .ok_or_else(|| UNAVAILABLE.to_owned())
    }

    struct Context {
        _dpi: DpiGuard,
        user: Identity,
        own_exe: String,
        system_dir: String,
        windows_dir: String,
    }

    impl Context {
        fn new() -> Result<Self, String> {
            desktop_check()?;
            // SAFETY: buffers come from read_name, lengths are UTF-16 code units.
            unsafe {
                Ok(Self {
                    _dpi: DpiGuard::enter()?,
                    user: identity(GetCurrentProcess())?,
                    own_exe: read_name(|p, n| GetModuleFileNameW(null_mut(), p, n))?,
                    system_dir: read_name(|p, n| GetSystemDirectoryW(p, n))?,
                    windows_dir: read_name(|p, n| GetWindowsDirectoryW(p, n))?,
                })
            }
        }

        fn inspect(&self, hwnd: HWND) -> Result<Verified, String> {
            let class = class_name(hwnd)?;
            // Filter before querying titles, paths or security state of other apps.
            if class != FIXTURE_CLASS && !class.eq_ignore_ascii_case("Notepad") {
                return Err(UNAVAILABLE.into());
            }
            let mut pid = 0;
            // SAFETY: Win32 validates opaque window handles. No pointers to
            // foreign memory or untrusted native hooks are used here.
            unsafe {
                let thread = GetWindowThreadProcessId(hwnd, &mut pid);
                if thread == 0
                    || pid == 0
                    || pid == GetCurrentProcessId()
                    || GetAncestor(hwnd, GA_ROOT) != hwnd
                    || !GetWindow(hwnd, GW_OWNER).is_null()
                    || IsWindowVisible(hwnd) == 0
                    || IsWindowEnabled(hwnd) == 0
                    || IsIconic(hwnd) != 0
                    || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_null()
                    || IsHungAppWindow(hwnd) != 0
                {
                    return Err(CHANGED.into());
                }
                let mut cloaked = 1u32;
                if DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED as u32,
                    addr_of_mut!(cloaked).cast(),
                    size_of::<u32>() as u32,
                ) != 0
                    || cloaked != 0
                {
                    return Err(CHANGED.into());
                }
                let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if raw.is_null() {
                    return Err(UNAVAILABLE.into());
                }
                let process = Handle(raw);
                if identity(process.0)? != self.user {
                    return Err(DESKTOP.into());
                }
                let exe = read_name(|p, mut n| {
                    if QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, p, &mut n) != 0 {
                        n
                    } else {
                        0
                    }
                })?;
                let mut family = [0u16; 256];
                let mut n = family.len() as u32;
                let package = match GetPackageFamilyName(process.0, &mut n, family.as_mut_ptr()) {
                    APPMODEL_ERROR_NO_PACKAGE => None,
                    ERROR_SUCCESS if n > 1 && n as usize <= family.len() => Some(
                        String::from_utf16(&family[..n as usize - 1]).map_err(|_| UNAVAILABLE)?,
                    ),
                    _ => return Err(UNAVAILABLE.into()),
                };
                let app = approved_app(
                    &class,
                    &exe,
                    &self.own_exe,
                    &self.system_dir,
                    &self.windows_dir,
                    package.as_deref(),
                )
                .ok_or(UNAVAILABLE)?;
                // Refuse unknown display affinity rather than trying another capture API.
                let mut affinity = u32::MAX;
                if GetWindowDisplayAffinity(hwnd, &mut affinity) == 0 || affinity != WDA_NONE {
                    return Err(PROTECTED.into());
                }
                let (mut birth, mut end, mut kernel, mut user) = (
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                );
                if GetProcessTimes(process.0, &mut birth, &mut end, &mut kernel, &mut user) == 0 {
                    return Err(CHANGED.into());
                }
                let generation =
                    (u64::from(birth.dwHighDateTime) << 32) | u64::from(birth.dwLowDateTime);
                let mut text = [0u16; 1026];
                let len = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
                if len <= 0 || len > 1024 {
                    return Err(CHANGED.into());
                }
                let title = String::from_utf16(&text[..len as usize]).map_err(|_| CHANGED)?;
                if app == App::Fixture
                    && !matches!(title.as_str(), "Okno Fixture" | "Okno Fixture 2")
                {
                    return Err(UNAVAILABLE.into());
                }
                let mut rect = RECT::default();
                let mut check_pid = 0;
                if GetClientRect(hwnd, &mut rect) == 0
                    || rect.left != 0
                    || rect.top != 0
                    || GetWindowThreadProcessId(hwnd, &mut check_pid) != thread
                    || check_pid != pid
                {
                    return Err(CHANGED.into());
                }
                let target = Target {
                    id: hwnd as usize as u64,
                    pid,
                    generation,
                    title,
                    width: rect.right as u32,
                    height: rect.bottom as u32,
                };
                // Reuse the core's title, dimensions and maximum allocation guards.
                check_target(&target)?;
                Ok(Verified {
                    target,
                    app,
                    thread,
                    hwnd,
                    _process: process,
                })
            }
        }

        fn recheck(&self, expected: &Target) -> Result<Verified, String> {
            desktop_check()?;
            let actual = self.inspect(handle(expected.id)?)?;
            if actual.target != *expected {
                return Err(CHANGED.into());
            }
            Ok(actual)
        }
    }

    // Holding the process handle throughout the operation prevents PID recycling.
    struct Verified {
        target: Target,
        app: App,
        thread: u32,
        hwnd: HWND,
        _process: Handle,
    }

    fn class_name(hwnd: HWND) -> Result<String, String> {
        let mut buf = [0u16; 256];
        // SAFETY: local buffer has room for n UTF-16 units including the terminator.
        let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len <= 0 || len as usize >= buf.len() - 1 {
            return Err(CHANGED.into());
        }
        String::from_utf16(&buf[..len as usize]).map_err(|_| CHANGED.into())
    }

    fn handle(id: u64) -> Result<HWND, String> {
        let value = usize::try_from(id).map_err(|_| CHANGED)?;
        if value == 0 {
            return Err(CHANGED.into());
        }
        Ok(value as HWND)
    }

    pub fn inspect(id: u64) -> Result<Target, String> {
        Ok(Context::new()?.inspect(handle(id)?)?.target)
    }

    #[cfg(feature = "gui")]
    const SWITCH_NOTEPAD: &str = "Переключение доступно только для обычного Блокнота.";
    #[cfg(feature = "gui")]
    const SWITCH_ORIGIN: &str = "Для переключения окно skyfade должно быть в фокусе.";
    #[cfg(feature = "gui")]
    const SWITCH_DENIED: &str = "Windows не разрешила переключение. Выберите окно вручную.";

    /// Same-user genuine Notepad only. Existing native inspection verifies
    /// package or system image, desktop, elevation, ownership and visibility.
    #[cfg(feature = "gui")]
    pub(crate) fn app_window(id: u64) -> Result<crate::app_catalog::AppWindow, String> {
        use crate::app_catalog::{AppId, AppWindow};
        let hwnd = handle(id)?;
        if !class_name(hwnd)?.eq_ignore_ascii_case("Notepad") {
            return Err(SWITCH_NOTEPAD.into());
        }
        let window = Context::new()?.inspect(hwnd)?;
        if window.app != App::Notepad {
            return Err(SWITCH_NOTEPAD.into());
        }
        AppWindow::new(AppId::Notepad, window.target)
    }

    #[cfg(feature = "gui")]
    fn activation_source() -> Result<HWND, String> {
        desktop_check()?;
        let mut pid = 0;
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: local output buffers have the documented sizes. Only
        // native foreground/GUI state is read, and only this UI thread may
        // request activation. No reading key states or synthetic input.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return Err(SWITCH_ORIGIN.into());
            }
            let thread = GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != GetCurrentProcessId()
                || thread == 0
                || thread != GetCurrentThreadId()
                || GetAncestor(hwnd, GA_ROOT) != hwnd
                || IsWindowVisible(hwnd) == 0
                || IsWindowEnabled(hwnd) == 0
                || IsIconic(hwnd) != 0
                || GetGUIThreadInfo(thread, &mut gui) == 0
                || gui.hwndActive != hwnd
                || gui.hwndFocus.is_null()
                || GetAncestor(gui.hwndFocus, GA_ROOT) != hwnd
                || gui.flags
                    & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                    != 0
                || !gui.hwndCapture.is_null()
                || !gui.hwndMenuOwner.is_null()
                || !gui.hwndMoveSize.is_null()
            {
                return Err(SWITCH_ORIGIN.into());
            }
            Ok(hwnd)
        }
    }

    /// Synchronous, direct skyfade UI gesture only. The caller has consumed a
    /// specific AppWindow grant. Honor Windows focus policy; no fallback to
    /// Alt-key synthesis, AttachThreadInput, ShowWindow or retries.
    #[cfg(feature = "gui")]
    pub(crate) fn activate_app_window(
        expected: &crate::app_catalog::AppWindow,
    ) -> Result<(), String> {
        use crate::app_catalog::AppId;
        if expected.app() != AppId::Notepad {
            return Err(SWITCH_NOTEPAD.into());
        }
        let context = Context::new()?;
        let source = activation_source()?;
        let target = context.recheck(expected.target())?;
        if target.app != App::Notepad {
            return Err(SWITCH_NOTEPAD.into());
        }
        if activation_source()? != source {
            return Err(SWITCH_ORIGIN.into());
        }
        // Keep the verified query handle alive and verify the HWND owner
        // again immediately before the single activation request.
        let mut pid = 0;
        // SAFETY: HWND comes from a verified currently visible Notepad
        // window; Win32 validates it and is allowed to reject this request.
        unsafe {
            if GetWindowThreadProcessId(target.hwnd, &mut pid) != target.thread
                || pid != target.target.pid
                || GetForegroundWindow() != source
                || IsWindowVisible(target.hwnd) == 0
                || IsWindowEnabled(target.hwnd) == 0
                || IsIconic(target.hwnd) != 0
            {
                return Err(CHANGED.into());
            }
            if SetForegroundWindow(target.hwnd) == 0 {
                return Err(SWITCH_DENIED.into());
            }
        }
        Ok(())
    }

    #[cfg(feature = "gui")]
    struct LocalSystemApp {
        executable: Vec<u16>,
        argv0: Vec<u16>,
        working_directory: Vec<u16>,
        environment: Vec<u16>,
    }

    #[cfg(feature = "gui")]
    fn verify_system_app(
        app: crate::desktop_commands::DesktopApp,
    ) -> Result<LocalSystemApp, String> {
        use crate::desktop_commands::DesktopApp;
        use windows_sys::Win32::{
            Storage::{
                FileSystem::{
                    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
                    INVALID_FILE_ATTRIBUTES,
                },
                Packaging::Appx::GetPackagesByPackageFamily,
            },
            System::SystemInformation::GetSystemWindowsDirectoryW,
        };
        let denied = "Это системное приложение недоступно.";
        let binary = match app {
            DesktopApp::Files => SystemBinary::Files,
            DesktopApp::Calculator => SystemBinary::Calculator,
        };
        desktop_check()?;
        // SAFETY: query this process's token and OS-known shared Windows
        // directories, never an environment path. The current user must
        // not be elevated, in Session 0 or using a UIAccess token.
        let (system_raw, windows_raw) = unsafe {
            let _ = identity(GetCurrentProcess())?;
            (
                read_name(|p, n| GetSystemDirectoryW(p, n))?,
                read_name(|p, n| GetSystemWindowsDirectoryW(p, n))?,
            )
        };
        let file = fixed_launch_path(binary, &system_raw, &windows_raw).ok_or(denied)?;
        let system_dir = local_path(&system_raw).ok_or(denied)?;
        let windows_dir = local_path(&windows_raw).ok_or(denied)?;
        let executable: Vec<_> = file.encode_utf16().chain([0]).collect();
        let working_directory: Vec<_> = system_dir.encode_utf16().chain([0]).collect();
        let windows: Vec<_> = windows_dir.encode_utf16().chain([0]).collect();
        // SAFETY: only exact local, known system paths are passed. Reject
        // redirected directories, mount points, symbolic links and aliases
        // rather than following them through another directory.
        unsafe {
            for path in [&working_directory, &windows] {
                let attrs = GetFileAttributesW(path.as_ptr());
                if attrs == INVALID_FILE_ATTRIBUTES
                    || attrs & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                        != FILE_ATTRIBUTE_DIRECTORY
                {
                    return Err(denied.into());
                }
            }
            let attrs = GetFileAttributesW(executable.as_ptr());
            if attrs == INVALID_FILE_ATTRIBUTES
                || attrs & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
            {
                return Err(denied.into());
            }
            if binary == SystemBinary::Calculator {
                // calc.exe is a system stub on supported desktop builds.
                // Only advertise it with the known Calculator package
                // registered for this user; never open Store as a fallback.
                let mut count = 0;
                let mut chars = 0;
                let status = GetPackagesByPackageFamily(
                    windows_sys::core::w!("Microsoft.WindowsCalculator_8wekyb3d8bbwe"),
                    &mut count,
                    null_mut(),
                    &mut chars,
                    null_mut(),
                );
                if (status != ERROR_INSUFFICIENT_BUFFER && status != ERROR_SUCCESS)
                    || count == 0
                    || chars == 0
                {
                    return Err(denied.into());
                }
            }
        }
        Ok(LocalSystemApp {
            executable,
            argv0: launch_argv0(&file),
            working_directory,
            environment: launch_environment(system_dir, windows_dir),
        })
    }

    #[cfg(feature = "gui")]
    pub(crate) fn control_available(app: crate::desktop_commands::DesktopApp) -> bool {
        verify_system_app(app).is_ok()
    }

    /// Synchronously called by the foreground skyfade UI after it consumes
    /// one explicit, typed approval. Do not retry a launch on failure.
    #[cfg(feature = "gui")]
    pub(crate) fn control_open(app: crate::desktop_commands::DesktopApp) -> Result<(), String> {
        use std::ptr::null;
        let initial = activation_source()?;
        let mut verified = verify_system_app(app)?;
        if activation_source()? != initial {
            return Err("Верните фокус в skyfade и подтвердите запуск заново.".into());
        }
        let start = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut created = PROCESS_INFORMATION::default();
        // SAFETY: CreateProcessW validates the explicit absolute image path,
        // primary token and privileges. Mutable argv0 has no user arguments.
        // No ShellExecute, alternate credentials, inherited handles, shell,
        // URL, extension association, environment PATH search or elevation.
        unsafe {
            if CreateProcessW(
                verified.executable.as_ptr(),
                verified.argv0.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_UNICODE_ENVIRONMENT,
                verified.environment.as_mut_ptr().cast(),
                verified.working_directory.as_ptr(),
                &start,
                &mut created,
            ) == 0
            {
                return Err("Windows не запустила это приложение.".into());
            }
            let _proc = Handle(created.hProcess);
            let _thread = Handle(created.hThread);
        }
        // This only acknowledges process creation, not a loaded app window.
        Ok(())
    }

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows runs the callback synchronously with a unique
        // pointer to a preallocated Vec. Never allocate or panic in the callback.
        let windows = unsafe { &mut *(data as *mut Vec<HWND>) };
        let mut class = [0u16; 32];
        // SAFETY: the OS writes at most the length of this local buffer.
        let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        let Some(name) = class.get(..n as usize) else {
            return 1;
        };
        if windows.len() < windows.capacity()
            && (ascii_name_is(name, FIXTURE_CLASS.as_bytes()) || ascii_name_is(name, b"Notepad"))
        {
            windows.push(hwnd);
        }
        1
    }

    pub fn list_targets() -> Result<Vec<Target>, String> {
        let context = Context::new()?;
        let mut windows: Vec<HWND> = Vec::with_capacity(512);
        // SAFETY: windows remains alive and uniquely borrowed until enumeration ends.
        if unsafe { EnumWindows(Some(collect), addr_of_mut!(windows) as LPARAM) } == 0 {
            return Err("Не удалось получить список окон.".into());
        }
        let mut targets = Vec::new();
        let mut reason = None;
        for hwnd in windows {
            match context.inspect(hwnd) {
                Ok(window) => targets.push(window.target),
                Err(e) if e == PROTECTED || e == DESKTOP => reason = Some(e),
                Err(_) => {}
            }
        }
        if targets.is_empty() {
            if let Some(reason) = reason {
                return Err(reason);
            }
        }
        Ok(targets)
    }

    struct Surface {
        dc: HDC,
        bitmap: HBITMAP,
        prior: HGDIOBJ,
    }
    impl Drop for Surface {
        fn drop(&mut self) {
            // SAFETY: restore the stock bitmap before releasing our objects,
            // including on all partially initialized error paths.
            unsafe {
                if !self.prior.is_null() {
                    SelectObject(self.dc, self.prior);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap);
                }
                DeleteDC(self.dc);
            }
        }
    }

    #[derive(PartialEq, Eq)]
    struct CaptureOrigin {
        window: HWND,
        thread: u32,
    }

    fn live_foreground() -> Result<CaptureOrigin, String> {
        desktop_check()?;
        let denied = "Просмотр доступен, пока главное окно skyfade в фокусе.";
        let mut pid = 0;
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut cloaked = 1u32;
        // SAFETY: local output buffers have the documented sizes. Compare
        // the actual foreground GUI thread/PID, not this capture worker.
        // No key/mouse states are read and no activation is attempted.
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() {
                return Err(denied.into());
            }
            let thread = GetWindowThreadProcessId(window, &mut pid);
            if thread == 0
                || pid != GetCurrentProcessId()
                || GetAncestor(window, GA_ROOT) != window
                || !GetWindow(window, GW_OWNER).is_null()
                || IsWindowVisible(window) == 0
                || IsWindowEnabled(window) == 0
                || IsIconic(window) != 0
                || IsHungAppWindow(window) != 0
                || MonitorFromWindow(window, MONITOR_DEFAULTTONULL).is_null()
                || GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
                || DwmGetWindowAttribute(
                    window,
                    DWMWA_CLOAKED as u32,
                    addr_of_mut!(cloaked).cast(),
                    size_of::<u32>() as u32,
                ) != 0
                || cloaked != 0
                // The pinned winit 0.30.13 gives its normal viewport this
                // class, distinct from our tray, keyboard and modal helpers.
                || class_name(window)? != "Window Class"
                || GetGUIThreadInfo(thread, &mut gui) == 0
                || gui.hwndActive != window
                || gui.hwndFocus.is_null()
                || GetAncestor(gui.hwndFocus, GA_ROOT) != window
                || gui.flags
                    & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                    != 0
                || !gui.hwndCapture.is_null()
                || !gui.hwndMenuOwner.is_null()
                || !gui.hwndMoveSize.is_null()
                || GetForegroundWindow() != window
            {
                return Err(denied.into());
            }
            Ok(CaptureOrigin { window, thread })
        }
    }

    fn recheck_capture_origin(origin: &Option<CaptureOrigin>) -> Result<(), String> {
        if let Some(expected) = origin {
            if live_foreground()? != *expected {
                return Err("Окно skyfade изменилось. Включите просмотр снова.".into());
            }
        }
        Ok(())
    }

    static CAPTURING: AtomicBool = AtomicBool::new(false);
    const CAPTURE_BUDGET: Duration = Duration::from_millis(600);

    fn capture_now(
        target: &Target,
        deadline: Instant,
        cancel: Option<&CaptureStop<'_>>,
    ) -> Result<Frame, String> {
        capture_checkpoint(cancel, deadline)?;
        let origin = if cancel.is_some() {
            Some(live_foreground()?)
        } else {
            None
        };
        let context = Context::new()?;
        let verified = context.recheck(target)?;
        capture_app_allowed(verified.app, origin.is_some())?;
        capture_checkpoint(cancel, deadline)?;
        let (width, height) = (target.width, target.height);
        let length = width as usize * height as usize * 4; // bounded in inspect()
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: a private memory DC owns this 32-bit top-down DIB. PrintWindow
        // paints only the validated window's client, never another window/screen.
        // No Rust slice aliases GDI's writable bitmap while the draw is pending.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(PROTECTED.into());
            }
            let mut surface = Surface {
                dc,
                bitmap: null_mut(),
                prior: null_mut(),
            };
            let mut bits: *mut c_void = null_mut();
            surface.bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if surface.bitmap.is_null() || bits.is_null() {
                return Err(PROTECTED.into());
            }
            bits.cast::<u8>().write_bytes(0, length);
            surface.prior = SelectObject(dc, surface.bitmap);
            let current = context.recheck(target)?;
            if surface.prior.is_null() || current.thread != verified.thread {
                return Err(CHANGED.into());
            }
            capture_app_allowed(current.app, origin.is_some())?;
            recheck_capture_origin(&origin)?;
            capture_checkpoint(cancel, deadline)?;
            if PrintWindow(verified.hwnd, dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT) == 0
                || GdiFlush() == 0
            {
                return Err(PROTECTED.into());
            }
            capture_checkpoint(cancel, deadline)?;
            let current = context.recheck(target)?;
            if current.thread != verified.thread {
                return Err(CHANGED.into());
            }
            capture_app_allowed(current.app, origin.is_some())?;
            recheck_capture_origin(&origin)?;
            capture_checkpoint(cancel, deadline)?;
            let rgba = convert_dib(slice::from_raw_parts(bits.cast::<u8>(), length))?;
            recheck_capture_origin(&origin)?;
            capture_checkpoint(cancel, deadline)?;
            Ok(Frame {
                width,
                height,
                rgba,
            })
        }
    }

    pub fn capture(target: &Target) -> Result<Frame, String> {
        // Keep even the pre-click comparison within the UI's
        // stall budget. A timeout never falls back to a desktop screenshot.
        check_target(target)?;
        let target = target.clone();
        bounded_capture(&CAPTURING, CAPTURE_BUDGET, move |deadline| {
            capture_now(&target, deadline, None)
        })
    }

    /// Local, read-only capture of one approved Notepad client. The caller
    /// provides a single-use preview permit, not a document/action grant.
    #[cfg(feature = "gui")]
    pub(crate) fn capture_live(
        target: &Target,
        permit: &crate::live_preview::Permit,
    ) -> Result<Frame, String> {
        crate::live_preview::check_source(target)?;
        permit.begin_capture(target)?;
        let budget = permit.remaining().ok_or(TIMED_OUT)?.min(CAPTURE_BUDGET);
        let pinned = target.clone();
        let worker_permit = permit.clone();
        let waiting = || permit.check_target(target);
        bounded_capture_with_stop(&CAPTURING, budget, Some(&waiting), move |deadline| {
            let check = || worker_permit.check_target(&pinned);
            capture_now(
                &pinned,
                deadline.min(worker_permit.deadline()),
                Some(&check),
            )
        })
    }

    fn message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Result<usize, String> {
        let mut result = 0;
        // SAFETY: callers use only documented system messages below WM_USER;
        // pointers live through the synchronous call and Windows marshals them.
        // UIPI and other OS restrictions remain in effect. Never retry a timeout.
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                msg,
                w,
                l,
                SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                100,
                &mut result,
            )
        };
        if sent == 0 {
            return Err(NATIVE_FAILED.into());
        }
        Ok(result)
    }

    fn caret(child: HWND) -> Result<u32, String> {
        let mut start = u32::MAX;
        let mut end = u32::MAX;
        message(
            child,
            EM_GETSEL,
            addr_of_mut!(start) as WPARAM,
            addr_of_mut!(end) as LPARAM,
        )?;
        if start == u32::MAX || start != end {
            return Err("Снимите выделение в документе, чтобы не заменить текст.".into());
        }
        Ok(start)
    }

    impl Verified {
        fn foreground(&self) -> Result<HWND, String> {
            desktop_check()?;
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let keys = [
                VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
            ];
            // SAFETY: sample only current modifier/button states at dispatch.
            unsafe {
                if GetForegroundWindow() != self.hwnd
                    || GetGUIThreadInfo(self.thread, &mut gui) == 0
                    || gui.hwndActive != self.hwnd
                    || gui.flags
                        & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                        != 0
                    || !gui.hwndCapture.is_null()
                    || !gui.hwndMenuOwner.is_null()
                    || !gui.hwndMoveSize.is_null()
                    || keys.iter().any(|&k| GetAsyncKeyState(i32::from(k)) < 0)
                {
                    return Err(FOCUS.into());
                }
            }
            Ok(gui.hwndFocus)
        }

        fn child(&self, child: HWND) -> Result<Control, String> {
            let mut pid = 0;
            // SAFETY: the selected process, GUI thread and parent must all
            // match. Never send text to a password, read-only or unknown field.
            unsafe {
                if child.is_null()
                    || IsChild(self.hwnd, child) == 0
                    || GetAncestor(child, GA_ROOT) != self.hwnd
                    || GetWindowThreadProcessId(child, &mut pid) != self.thread
                    || pid != self.target.pid
                    || IsWindowVisible(child) == 0
                    || IsWindowEnabled(child) == 0
                    || IsWindowUnicode(child) == 0
                {
                    return Err(CONTROL.into());
                }
                let style = GetWindowLongW(child, GWL_STYLE);
                if style == 0 {
                    return Err(CONTROL.into());
                }
                let control = approved_control(
                    self.app,
                    &class_name(child)?,
                    GetDlgCtrlID(child),
                    style & ES_MULTILINE != 0,
                    style & (ES_PASSWORD | ES_READONLY) != 0,
                )
                .ok_or(CONTROL)?;
                if control == Control::Editor && message(child, EM_GETPASSWORDCHAR, 0, 0)? != 0 {
                    return Err(CONTROL.into());
                }
                Ok(control)
            }
        }

        fn hit(&self, x: u32, y: u32) -> Result<(HWND, Control, LPARAM), String> {
            let mut point = POINT {
                x: x as i32,
                y: y as i32,
            };
            let mut rect = RECT::default();
            // SAFETY: hit testing uses the real topmost visible window at this
            // pixel, so an overlay or a moved/covered point fails closed.
            unsafe {
                // ScreenToClient does not support mirrored window layouts.
                if GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL != 0 {
                    return Err(COORDINATES.into());
                }
                if ClientToScreen(self.hwnd, &mut point) == 0 {
                    return Err(CHANGED.into());
                }
                let child = WindowFromPoint(point);
                let kind = self.child(child)?;
                if GetWindowLongW(child, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL != 0 {
                    return Err(COORDINATES.into());
                }
                let _dpi = DpiGuard::child_space(child, &mut point)?;
                if ScreenToClient(child, &mut point) == 0 || GetClientRect(child, &mut rect) == 0 {
                    return Err(CHANGED.into());
                }
                let packed =
                    packed_point(point.x, point.y, rect.right, rect.bottom).ok_or(CONTROL)?;
                Ok((child, kind, packed))
            }
        }
    }

    pub fn execute(target: &Target, action: &Action) -> Result<(), String> {
        check_action(target, action)?;
        let context = Context::new()?;
        let window = context.recheck(target)?;
        let focus = window.foreground()?;
        match action {
            Action::TypeText(text) => {
                if window.child(focus)? != Control::Editor {
                    return Err(CONTROL.into());
                }
                let before = caret(focus)?;
                let content: Vec<_> = text.encode_utf16().chain([0]).collect();
                let current = context.recheck(target)?;
                if current.child(focus)? != Control::Editor
                    || caret(focus)? != before
                    || current.foreground()? != focus
                {
                    return Err(FOCUS.into());
                }
                // TRUE enables a single undo. No clipboard contents or key
                // sequences are read or written, and no submit key is sent.
                message(focus, EM_REPLACESEL, 1, content.as_ptr() as LPARAM)?;
                if caret(focus).ok() != before.checked_add(content.len() as u32 - 1) {
                    return Err(NATIVE_FAILED.into());
                }
            }
            Action::Click { x, y } => {
                let hit = window.hit(*x, *y)?;
                let current = context.recheck(target)?;
                let (child, control, point) = current.hit(*x, *y)?;
                if hit != (child, control, point) || current.foreground()? != focus {
                    return Err(FOCUS.into());
                }
                match control {
                    Control::Counter => {
                        message(child, BM_CLICK, 0, 0)?;
                    }
                    Control::Editor => {
                        // Both halves stay bound to the exact child. Unlike
                        // SendInput these cannot spill into a newly focused app.
                        message(child, WM_LBUTTONDOWN, 1, point)?;
                        message(child, WM_LBUTTONUP, 0, point)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_conversion_preserves_each_channel_and_ignores_padding_byte() {
        let mut bytes = vec![0x11];
        let mut expected = Vec::new();
        for b in 0..=u8::MAX {
            let g = b.wrapping_mul(13).wrapping_add(2);
            let r = b.rotate_left(5);
            bytes.extend_from_slice(&[b, g, r, !b]);
            expected.extend_from_slice(&[r, g, b, 255]);
        }
        // A byte-offset input also catches any accidental aligned u32 cast.
        assert_eq!(convert_dib(&bytes[1..]).unwrap(), expected);
    }

    #[test]
    fn desktop_and_class_comparisons_are_exact_ascii() {
        let name: Vec<_> = "DeFaUlT".encode_utf16().collect();
        assert!(ascii_name_is(&name, b"Default"));
        assert!(!ascii_name_is(&name, b"Defaul"));
        assert!(!ascii_name_is(&name, b"Default1"));
        let mut spoof = name;
        spoof[0] += 256;
        assert!(!ascii_name_is(&spoof, b"Default"));
        for desktop in ["Winlogon", "Screen-saver", "Default ", "default\0", ""] {
            let units: Vec<_> = desktop.encode_utf16().collect();
            assert!(!ascii_name_is(&units, b"Default"));
        }
    }

    #[test]
    fn native_paths_do_not_resolve_unc_devices_or_aliases() {
        assert_eq!(
            local_path(r"\\?\C:\Users\Окно\app.exe"),
            Some(r"C:\Users\Окно\app.exe")
        );
        assert_eq!(local_path(r"D:\File.EXE"), Some(r"D:\File.EXE"));
        for path in [
            "",
            "relative.exe",
            "C:",
            r"\Users\Okno.exe",
            r"\\share\folder\okno-fixture.exe",
            r"\\?\UNC\server\okno-fixture.exe",
            r"\\.\PhysicalDrive0",
            r"C:\Apps\..\okno.exe",
            r"C:\Apps.\okno.exe",
            r"C:\Apps \okno.exe",
            r"C:\Apps\file:okno.exe",
            r"C:\Apps\\okno.exe",
            r"Z:unrooted.exe",
            "C:\\broken\0path.exe",
        ] {
            assert_eq!(local_path(path), None, "{path}");
        }
    }

    #[test]
    fn stalled_capture_cannot_queue_or_deliver_to_another_request() {
        static GATE: AtomicBool = AtomicBool::new(false);
        let (unblock, worker) = mpsc::channel::<u8>();
        let stalled = bounded_capture(&GATE, Duration::from_millis(12), move |_| {
            worker
                .recv_timeout(Duration::from_secs(3))
                .map_err(|_| "worker timed out".into())
        });
        assert_eq!(stalled, Err(TIMED_OUT.into()));
        // A new task is rejected before spawning another native worker.
        let second = bounded_capture(&GATE, Duration::from_secs(1), |_| Ok(12u8));
        assert_eq!(second, Err(BUSY.into()));
        unblock.send(77).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while GATE.load(Ordering::Acquire) && Instant::now() < until {
            thread::yield_now();
        }
        assert_eq!(
            bounded_capture(&GATE, Duration::from_secs(1), |_| Ok(25u8)),
            Ok(25)
        );
    }

    #[test]
    fn production_live_view_requires_real_notepad_not_the_fixture() {
        assert!(capture_app_allowed(App::Notepad, true).is_ok());
        assert!(capture_app_allowed(App::Fixture, true).is_err());
        assert!(capture_app_allowed(App::Fixture, false).is_ok());
    }

    #[test]
    fn stopped_preview_cannot_start_the_native_job() {
        static GATE: AtomicBool = AtomicBool::new(false);
        let refused = || Err("user stopped".into());
        let res =
            bounded_capture_with_stop::<()>(&GATE, Duration::from_secs(2), Some(&refused), |_| {
                panic!("a stopped preview must not start native capture")
            });
        assert_eq!(res, Err("user stopped".into()));
        assert!(!GATE.load(Ordering::Acquire));
    }

    #[test]
    fn cancellation_keeps_native_lease_until_stalled_capture_returns() {
        use std::sync::Arc;
        static GATE: AtomicBool = AtomicBool::new(false);
        let stop = Arc::new(AtomicBool::new(false));
        let waiting = stop.clone();
        let (entered_tx, entered) = mpsc::channel();
        let (finish_tx, finish) = mpsc::channel::<u8>();
        let (closed_tx, closed) = mpsc::channel();
        let caller = thread::spawn(move || {
            let check = || {
                if waiting.load(Ordering::Acquire) {
                    Err("user stopped".into())
                } else {
                    Ok(())
                }
            };
            let result =
                bounded_capture_with_stop(&GATE, Duration::from_secs(4), Some(&check), move |_| {
                    entered_tx.send(()).map_err(|_| "test stopped")?;
                    finish
                        .recv_timeout(Duration::from_secs(4))
                        .map_err(|_| "test stalled".into())
                });
            let _ = closed_tx.send(result);
        });
        entered.recv_timeout(Duration::from_secs(1)).unwrap();
        stop.store(true, Ordering::Release);
        assert_eq!(
            closed.recv_timeout(Duration::from_secs(1)).unwrap(),
            Err("user stopped".into())
        );
        assert_eq!(
            bounded_capture(&GATE, Duration::from_millis(25), |_| Ok(42u8)),
            Err(BUSY.into())
        );
        finish_tx.send(99).unwrap();
        caller.join().unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        while GATE.load(Ordering::Acquire) && Instant::now() < until {
            thread::yield_now();
        }
        assert_eq!(
            bounded_capture(&GATE, Duration::from_secs(1), |_| Ok(42u8)),
            Ok(42)
        );
    }

    #[test]
    fn failed_capture_releases_lease_before_next_attempt() {
        static GATE: AtomicBool = AtomicBool::new(false);
        for _ in 0..5 {
            let failed =
                bounded_capture::<()>(&GATE, Duration::from_secs(1), |_| Err("denied".into()));
            assert_eq!(failed, Err("denied".into()));
            assert!(!GATE.load(Ordering::Acquire));
        }
    }

    fn allow(class: &str, exe: &str, family: Option<&str>) -> Option<App> {
        approved_app(
            class,
            exe,
            r"C:\Apps\Окно\okno-assistant.exe",
            r"C:\Windows\System32",
            r"C:\Windows",
            family,
        )
    }

    #[test]
    fn exact_windows_notepad_or_authentic_store_family() {
        for exe in [
            r"C:\WINDOWS\system32\NOTEPAD.exe",
            r"C:\Windows\notepad.exe",
        ] {
            assert_eq!(allow("Notepad", exe, None), Some(App::Notepad));
        }
        let store = r"D:\Apps\Notepad_123\Notepad.exe";
        assert_eq!(
            allow("Notepad", store, Some(NOTEPAD_FAMILY)),
            Some(App::Notepad)
        );
        assert_eq!(allow("Notepad", store, None), None);
        assert_eq!(
            allow("Notepad", store, Some("Microsoft.WindowsNotepad_fake")),
            None
        );
        assert_eq!(
            allow(
                "Notepad",
                r"C:\Windows\System32\example.exe",
                Some(NOTEPAD_FAMILY)
            ),
            None
        );
        assert_eq!(allow("Other", r"C:\Windows\notepad.exe", None), None);
        assert_eq!(allow("Notepad", r"D:\Windows\notepad.exe", None), None);
        assert_eq!(
            allow("Notepad", r"C:\Windows\System32\notepad.exe.tmp", None),
            None
        );
    }

    #[test]
    fn fixture_must_be_the_sibling_and_class_must_match() {
        let path = r"C:\Apps\Окно\okno-fixture.exe";
        assert_eq!(allow(FIXTURE_CLASS, path, None), Some(App::Fixture));
        // The shipping controller is renamed but the bundled QA fixture
        // keeps its filename. Long loader paths and Cyrillic are supported.
        assert_eq!(
            approved_app(
                FIXTURE_CLASS,
                r"D:\Загрузки\Мои программы\skyfade\okno-fixture.exe",
                r"\\?\D:\Загрузки\Мои программы\skyfade\skyfade.exe",
                r"C:\Windows\System32",
                r"C:\Windows",
                None,
            ),
            Some(App::Fixture)
        );
        assert_eq!(allow("Notepad", path, None), None);
        assert_eq!(allow(FIXTURE_CLASS, path, Some(NOTEPAD_FAMILY)), None);
        for fake in [
            r"okno-fixture.exe",
            r"C:\Apps\Окно\..\okno-fixture.exe",
            r"C:\Apps\Окно-2\okno-fixture.exe",
            r"C:\Temp\okno-fixture.exe",
            r"C:\Apps\Окно\okno-fixture.exe.bak",
            r"C:\Apps\Окно\okno-assistant.exe",
        ] {
            assert_eq!(allow(FIXTURE_CLASS, fake, None), None, "{fake}");
        }
    }

    #[test]
    fn fixture_button_cannot_be_substituted_or_forwarded() {
        assert_eq!(
            approved_control(App::Fixture, "Button", BUTTON_ID, false, false),
            Some(Control::Counter)
        );
        assert_eq!(
            approved_control(App::Fixture, "Button", 1, false, false),
            None
        );
        assert_eq!(
            approved_control(App::Notepad, "Button", BUTTON_ID, false, false),
            None
        );
        assert_eq!(
            approved_control(App::Fixture, "EDIT", INPUT_ID, false, false),
            Some(Control::Editor)
        );
        assert_eq!(
            approved_control(App::Fixture, "EDIT", INPUT_ID, false, true),
            None
        );
        assert_eq!(
            approved_control(App::Fixture, "EDIT", BUTTON_ID, false, false),
            None
        );
    }

    #[test]
    fn no_unknown_non_document_or_sensitive_controls() {
        for class in ["Edit", "RichEditD2DPT", "RichEdit20W", "RICHEDIT50W"] {
            assert_eq!(
                approved_control(App::Notepad, class, 1, true, false),
                Some(Control::Editor)
            );
            assert_eq!(approved_control(App::Notepad, class, 1, false, false), None);
            assert_eq!(approved_control(App::Notepad, class, 1, true, true), None);
        }
        for class in ["Static", "Button", "OtherEdit", "Document", "Edit\0"] {
            assert_eq!(
                approved_control(App::Notepad, class, INPUT_ID, true, false),
                None
            );
        }
    }

    #[test]
    fn signed_click_coordinates_do_not_wrap_or_hit_edges() {
        assert_eq!(packed_point(0, 0, 1, 1), Some(0));
        assert_eq!(packed_point(240, 218, 480, 300), Some(0x00da00f0));
        assert_eq!(packed_point(32767, 32767, 32768, 32768), Some(0x7fff7fff));
        for (x, y) in [
            (-1, 0),
            (0, -1),
            (480, 299),
            (479, 300),
            (i32::MAX, i32::MAX),
        ] {
            assert_eq!(packed_point(x, y, 480, 300), None);
        }
        assert_eq!(packed_point(32768, 0, 40000, 1), None);
    }

    #[test]
    fn os_launch_only_resolves_the_two_shared_system_binaries() {
        let win = r"D:\Windows Test";
        let sys = r"D:\WINDOWS TEST\System32";
        assert_eq!(
            fixed_launch_path(SystemBinary::Files, sys, win).as_deref(),
            Some(r"D:\Windows Test\explorer.exe")
        );
        assert_eq!(
            fixed_launch_path(SystemBinary::Calculator, sys, win).as_deref(),
            Some(r"D:\WINDOWS TEST\System32\calc.exe")
        );
        for (system, windows) in [
            (r"C:\Windows\SysWOW64", r"C:\Windows"),
            (r"C:\User\Windows\System32", r"C:\Windows"),
            (r"C:\Windows\System32", r"D:\Windows"),
            (r"C:\Windows\..\System32", r"C:\Windows"),
            (r"\\share\Windows\System32", r"\\share\Windows"),
            (r"Windows\System32", r"Windows"),
            (r"C:\Windows;C:\Other\System32", r"C:\Windows;C:\Other"),
            (r"C:\Windows.\System32", r"C:\Windows."),
            (r#"C:\Windows"\System32"#, r#"C:\Windows""#),
        ] {
            for binary in [SystemBinary::Files, SystemBinary::Calculator] {
                assert!(fixed_launch_path(binary, system, windows).is_none());
            }
        }
    }

    #[test]
    fn windows_launch_argv_and_environment_are_not_inherited() {
        let directory = r"D:\Windows Test";
        let system = r"D:\Windows Test\System32";
        let path = fixed_launch_path(SystemBinary::Files, system, directory).unwrap();
        let argv = launch_argv0(&path);
        assert_eq!(
            String::from_utf16(&argv[..argv.len() - 1]).unwrap(),
            r#""D:\Windows Test\explorer.exe""#
        );
        assert_eq!(argv.last(), Some(&0));
        let env = launch_environment(system, directory);
        assert!(env.ends_with(&[0, 0]));
        let strings = env
            .split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf16(s).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            strings,
            [
                r"Path=D:\Windows Test\System32;D:\Windows Test",
                r"SystemDrive=D:",
                r"SystemRoot=D:\Windows Test",
                r"windir=D:\Windows Test",
            ]
        );
    }

    #[test]
    fn pixels_are_rgba_opaque_and_uniform_or_partial_frames_are_rejected() {
        assert_eq!(
            convert_dib(&[7, 19, 131, 0, 131, 0, 5, 83]).unwrap(),
            vec![131, 19, 7, 255, 5, 0, 131, 255]
        );
        for invalid in [&[][..], &[0; 7], &[255; 16], &[0, 0, 0, 100, 0, 0, 0, 127]] {
            assert!(convert_dib(invalid).is_err());
        }
    }
}
