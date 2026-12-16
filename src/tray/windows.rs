//! Windows notification-area lifecycle. The worker's hidden top-level window
//! receives only Shell events and owns its Win32 resources. It never captures
//! the screen, listens to input, reads keys, or runs application commands.
//!
//! Microsoft Win32 documentation:
//! https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shell_notifyiconw
//! https://learn.microsoft.com/windows/win32/api/shellapi/ns-shellapi-notifyicondataw
//! https://learn.microsoft.com/windows/win32/shell/taskbar#taskbar-creation-notification

use super::TrayEvent;

const ICON_ID: u16 = 1;
const SHOW_ID: usize = 1;
const STOP_ID: usize = 2;
const KEYS_ID: usize = 3;
const EXIT_ID: usize = 4;
const QUICK_SESSION_ID: usize = 5;

fn selected_item(id: usize) -> Option<TrayEvent> {
    match id {
        SHOW_ID => Some(TrayEvent::Show),
        STOP_ID => Some(TrayEvent::Stop),
        KEYS_ID => Some(TrayEvent::OpenKeys),
        EXIT_ID => Some(TrayEvent::Exit),
        QUICK_SESSION_ID => Some(TrayEvent::QuickSession),
        _ => None,
    }
}

fn shell_event(payload: usize) -> Option<u32> {
    let packed = u32::try_from(payload).ok()?;
    ((packed >> 16) == u32::from(ICON_ID)).then_some(packed & 0xffff)
}

#[cfg(target_os = "windows")]
pub(super) use native::WindowsTray;

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use std::{
        cell::Cell,
        mem::size_of,
        panic::{catch_unwind, AssertUnwindSafe},
        ptr::{null, null_mut},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc, Mutex,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows_sys::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
            System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
            UI::{
                HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
                Shell::{
                    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP,
                    NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION,
                    NINF_KEY, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
                    NOTIFYICON_VERSION_4,
                },
                WindowsAndMessaging::*,
            },
        },
    };

    const SHELL_CALLBACK: u32 = WM_APP + 0x210;
    const SHUTDOWN: u32 = WM_APP + 0x211;
    const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
    const START_WAIT: Duration = Duration::from_millis(900);
    const DROP_WAIT: Duration = Duration::from_millis(200);
    const UNAVAILABLE: &str = "Область уведомлений Windows недоступна.";

    /// Background event loop only. The caller must enqueue events for the UI
    /// and request repaint, then return immediately without blocking.
    pub struct WindowsTray {
        shared: Arc<Shared>,
        worker: Option<JoinHandle<()>>,
        done: mpsc::Receiver<()>,
    }

    struct Shared {
        present: AtomicBool,
        closing: AtomicBool,
        // The worker clears its HWND under the same lock, before destroying
        // it, so drop never posts to a different window with a recycled ID.
        window: Mutex<Option<usize>>,
        event: Box<dyn Fn(TrayEvent) + Send + Sync>,
    }

    impl Shared {
        fn closing(&self) -> bool {
            self.closing.load(Ordering::Acquire)
        }

        fn set_present(&self, value: bool) -> bool {
            self.present.swap(value, Ordering::AcqRel)
        }

        fn notify(&self, event: TrayEvent) {
            if !self.closing() {
                // A faulty UI callback must never unwind into the window proc.
                let _ = catch_unwind(AssertUnwindSafe(|| (self.event)(event)));
            }
        }
    }

    impl WindowsTray {
        pub fn new(on_event: impl Fn(TrayEvent) + Send + Sync + 'static) -> Result<Self, String> {
            let shared = Arc::new(Shared {
                present: AtomicBool::new(false),
                closing: AtomicBool::new(false),
                window: Mutex::new(None),
                event: Box::new(on_event),
            });
            let work = shared.clone();
            let (ready_tx, ready) = mpsc::sync_channel(1);
            let (done_tx, done) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name("skyfade-tray".into())
                .spawn(move || {
                    event_loop(work, ready_tx);
                    let _ = done_tx.send(());
                })
                .map_err(|_| UNAVAILABLE.to_owned())?;
            let tray = Self {
                shared,
                worker: Some(worker),
                done,
            };
            match ready.recv_timeout(START_WAIT) {
                Ok(Ok(())) => Ok(tray),
                Ok(Err(err)) => Err(err),
                Err(_) => Err(UNAVAILABLE.into()),
            }
        }

        pub fn available(&self) -> bool {
            !self.shared.closing()
                && self.shared.present.load(Ordering::Acquire)
                // Never hide the main UI if Explorer has disappeared and
                // has not yet broadcast a new TaskbarCreated notification.
                // SAFETY: this read-only query does not touch other windows.
                && !unsafe { GetShellWindow() }.is_null()
        }

        pub fn pump(&mut self) {
            // GetMessage blocks on the native worker; no periodic polling.
        }
    }

    impl Drop for WindowsTray {
        fn drop(&mut self) {
            self.shared.closing.store(true, Ordering::Release);
            self.shared.set_present(false);
            if let Ok(window) = self.shared.window.lock() {
                if let Some(window) = *window {
                    // SAFETY: window belongs to the worker and cannot be
                    // destroyed until this lock is released. Post is async.
                    unsafe { PostMessageW(window as HWND, SHUTDOWN, 0, 0) };
                }
            }
            if let Some(worker) = self.worker.take() {
                // A late or unresponsive Shell call must not hang UI exit.
                // The worker still owns its state until eventual teardown.
                if self.done.recv_timeout(DROP_WAIT).is_ok() || worker.is_finished() {
                    let _ = worker.join();
                }
            }
        }
    }

    struct TrayWindow {
        window: HWND,
        _class: Class,
        state: Box<WindowState>,
    }

    struct WindowState {
        shared: Arc<Shared>,
        instance: HINSTANCE,
        restart_message: u32,
        icon_busy: Cell<bool>,
        menu_open: Cell<bool>,
        quit: Cell<bool>,
    }

    struct Class {
        name: Vec<u16>,
        instance: HINSTANCE,
    }

    impl Drop for Class {
        fn drop(&mut self) {
            // SAFETY: this class belongs to the event worker and no window
            // still uses it. Its UTF-16 name is kept alive through this call.
            unsafe { UnregisterClassW(self.name.as_ptr(), self.instance) };
        }
    }

    impl TrayWindow {
        fn new(shared: Arc<Shared>) -> Result<Self, String> {
            // SAFETY: these operations use the current process or fixed
            // strings. The stable Box is available through the window's
            // own user data after creation, until just before destruction.
            unsafe {
                if shared.closing() || GetShellWindow().is_null() {
                    return Err(UNAVAILABLE.into());
                }
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let instance = GetModuleHandleW(null());
                let restart_message = RegisterWindowMessageW(w!("TaskbarCreated"));
                if instance.is_null() || restart_message == 0 {
                    return Err(UNAVAILABLE.into());
                }
                let name = format!("skyfade.Tray.{}", GetCurrentThreadId())
                    .encode_utf16()
                    .chain([0])
                    .collect::<Vec<_>>();
                let registered = RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: instance,
                    lpszClassName: name.as_ptr(),
                    ..Default::default()
                });
                if registered == 0 {
                    return Err(UNAVAILABLE.into());
                }
                let class = Class { name, instance };
                let state = Box::new(WindowState {
                    shared,
                    instance,
                    restart_message,
                    icon_busy: Cell::new(false),
                    menu_open: Cell::new(false),
                    quit: Cell::new(false),
                });
                // A message-only window would miss the Shell broadcast.
                // WS_EX_TOOLWINDOW and no WS_VISIBLE create no taskbar button.
                let window = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class.name.as_ptr(),
                    w!("skyfade"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    class.instance,
                    null(),
                );
                if window.is_null() {
                    return Err(UNAVAILABLE.into());
                }
                let owned = Self {
                    window,
                    _class: class,
                    state,
                };
                SetWindowLongPtrW(
                    window,
                    GWLP_USERDATA,
                    &*owned.state as *const WindowState as isize,
                );
                if GetWindowLongPtrW(window, GWLP_USERDATA)
                    != &*owned.state as *const WindowState as isize
                {
                    return Err(UNAVAILABLE.into());
                }
                if let Ok(mut slot) = owned.state.shared.window.lock() {
                    *slot = Some(window as usize);
                }
                Ok(owned)
            }
        }
    }

    impl Drop for TrayWindow {
        fn drop(&mut self) {
            if let Ok(mut slot) = self.state.shared.window.lock() {
                *slot = None;
            }
            let was_present = self.state.shared.set_present(false);
            // SAFETY: we are still on the owning thread, with Box and class
            // intact. NIM_DELETE can safely be sent for an already-lost icon.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(self.window));
                DestroyWindow(self.window);
            }
            if was_present {
                self.state.shared.notify(TrayEvent::Show);
            }
        }
    }

    fn event_loop(shared: Arc<Shared>, ready: mpsc::SyncSender<Result<(), String>>) {
        let tray = match TrayWindow::new(shared) {
            Ok(tray) => tray,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        if !tray.state.update_icon(tray.window, false) {
            let _ = ready.send(Err(UNAVAILABLE.into()));
            return;
        }
        if ready.send(Ok(())).is_err() || tray.state.shared.closing() {
            return;
        }
        let mut msg = MSG::default();
        // SAFETY: thread owns this message queue and local message buffer.
        unsafe {
            while !tray.state.shared.closing()
                && !tray.state.quit.get()
                && GetMessageW(&mut msg, null_mut(), 0, 0) > 0
            {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: u32::from(ICON_ID),
            ..Default::default()
        }
    }

    struct Icon {
        handle: HICON,
        owned: bool,
    }

    impl Icon {
        fn load(instance: HINSTANCE) -> Self {
            // SAFETY: the icon uses embedded resource ID 1 from this module,
            // not a filesystem name. Fallback handle is OS-owned.
            unsafe {
                let width = GetSystemMetrics(SM_CXSMICON).clamp(16, 256);
                let height = GetSystemMetrics(SM_CYSMICON).clamp(16, 256);
                let handle = LoadImageW(instance, 1usize as PCWSTR, IMAGE_ICON, width, height, 0);
                if handle.is_null() {
                    Self {
                        handle: LoadIconW(null_mut(), IDI_APPLICATION),
                        owned: false,
                    }
                } else {
                    Self {
                        handle,
                        owned: true,
                    }
                }
            }
        }
    }

    impl Drop for Icon {
        fn drop(&mut self) {
            if self.owned {
                // SAFETY: non-shared icon returned by LoadImageW, once.
                unsafe { DestroyIcon(self.handle) };
            }
        }
    }

    impl WindowState {
        fn update_icon(&self, hwnd: HWND, restarting: bool) -> bool {
            if self.shared.closing() || self.quit.get() || self.icon_busy.replace(true) {
                return false;
            }
            let _busy = ResetFlag(&self.icon_busy);
            let previously_present = self.shared.set_present(false);
            let icon = Icon::load(self.instance);
            let mut item = icon_data(hwnd);
            item.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            item.uCallbackMessage = SHELL_CALLBACK;
            item.hIcon = icon.handle;
            for (dest, c) in item.szTip.iter_mut().zip("skyfade".encode_utf16()) {
                *dest = c;
            }
            // SAFETY: item is a fully initialized local structure, only our
            // own icon is touched. Shell copies the pixels before returning.
            let added = unsafe {
                !item.hIcon.is_null()
                    && (Shell_NotifyIconW(NIM_ADD, &item) != 0
                        // DPI broadcasts can occur without removing our icon.
                        || (restarting && Shell_NotifyIconW(NIM_MODIFY, &item) != 0))
            };
            let mut version = icon_data(hwnd);
            version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let good = added
                && !self.shared.closing()
                // SAFETY: only our fully initialized icon identity/version.
                && unsafe { Shell_NotifyIconW(NIM_SETVERSION, &version) != 0 };
            if good && !self.shared.closing() && !self.quit.get() {
                self.shared.set_present(true);
                return true;
            }
            // No legacy event interpretation on failure. If Explorer cannot
            // restore the icon, reshow UI rather than strand a hidden app.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd)) };
            if previously_present {
                self.shared.notify(TrayEvent::Show);
            }
            false
        }

        fn request_menu(&self, hwnd: HWND) {
            if self.shared.closing() || self.quit.get() || self.menu_open.replace(true) {
                return;
            }
            let _open = ResetFlag(&self.menu_open);
            if let Some(event) = run_menu(hwnd) {
                if !self.quit.get() && self.shared.present.load(Ordering::Acquire) {
                    self.shared.notify(event);
                }
            }
        }

        fn close_loop(&self) {
            self.quit.set(true);
            // SAFETY: this runs on the owner thread. Cancel only its native
            // popup menu, then let the outer loop release HWND and icon.
            unsafe {
                if self.menu_open.get() {
                    EndMenu();
                }
                PostQuitMessage(0);
            }
        }
    }

    struct ResetFlag<'a>(&'a Cell<bool>);
    impl Drop for ResetFlag<'_> {
        fn drop(&mut self) {
            self.0.set(false);
        }
    }

    struct Menu(HMENU);
    impl Drop for Menu {
        fn drop(&mut self) {
            // SAFETY: owns a successful CreatePopupMenu for this callback
            // and the menu loop has returned before it gets destroyed.
            unsafe { DestroyMenu(self.0) };
        }
    }

    fn menu_location(hwnd: HWND) -> Option<POINT> {
        // For NOTIFYICON_VERSION_4, WM_CONTEXTMENU wParam has no documented
        // coordinates (unlike NIN_SELECT and mouse messages). The icon rect
        // also provides a sensible keyboard context-menu anchor.
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: u32::from(ICON_ID),
            ..Default::default()
        };
        let mut rect = RECT::default();
        let mut cursor = POINT::default();
        // SAFETY: calls use our icon identity and local output buffers.
        unsafe {
            if Shell_NotifyIconGetRect(&id, &mut rect) == 0
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                Some(POINT {
                    x: rect.left,
                    y: rect.top,
                })
            } else if GetCursorPos(&mut cursor) != 0 {
                Some(cursor)
            } else {
                None
            }
        }
    }

    fn run_menu(hwnd: HWND) -> Option<TrayEvent> {
        let at = menu_location(hwnd)?;
        // SAFETY: menu is owned by this callback, text is static UTF-16.
        // SetForegroundWindow is only for our hidden menu owner and only in
        // response to a tray gesture, as required by TrackPopupMenu docs.
        unsafe {
            let handle = CreatePopupMenu();
            if handle.is_null() {
                return None;
            }
            let menu = Menu(handle);
            for (id, label) in [
                (SHOW_ID, w!("Открыть skyfade")),
                (QUICK_SESSION_ID, w!("Быстрая сессия")),
                (STOP_ID, w!("Остановить текущую работу")),
                (KEYS_ID, w!("Ключи API…")),
            ] {
                if AppendMenuW(menu.0, MF_STRING, id, label) == 0 {
                    return None;
                }
            }
            if AppendMenuW(menu.0, MF_SEPARATOR, 0, null()) == 0
                || AppendMenuW(menu.0, MF_STRING, EXIT_ID, w!("Выйти из skyfade")) == 0
            {
                return None;
            }
            SetMenuDefaultItem(menu.0, SHOW_ID as u32, 0);
            SetForegroundWindow(hwnd);
            let selected = TrackPopupMenu(
                menu.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_WORKAREA,
                at.x,
                at.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            if selected == 0 {
                Shell_NotifyIconW(NIM_SETFOCUS, &icon_data(hwnd));
            }
            selected_item(selected as usize)
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
    ) -> LRESULT {
        // SAFETY: user data is initialized by our worker after creation,
        // never from a message. The Box outlives every callback. Cell access
        // stays on this thread, including nested native menu callbacks.
        unsafe {
            let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
            let Some(state) = state.as_ref() else {
                return DefWindowProcW(hwnd, message, w, l);
            };
            match message {
                SHELL_CALLBACK if state.shared.present.load(Ordering::Acquire) => {
                    match shell_event(l as usize) {
                        Some(NIN_SELECT | KEY_SELECT) => state.shared.notify(TrayEvent::Show),
                        Some(WM_CONTEXTMENU) => state.request_menu(hwnd),
                        _ => {}
                    }
                    0
                }
                message if message == state.restart_message => {
                    state.update_icon(hwnd, true);
                    0
                }
                SHUTDOWN | WM_CLOSE => {
                    state.close_loop();
                    0
                }
                WM_ENDSESSION if w != 0 => {
                    state.shared.notify(TrayEvent::Exit);
                    state.shared.closing.store(true, Ordering::Release);
                    state.close_loop();
                    0
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    DefWindowProcW(hwnd, message, w, l)
                }
                _ => DefWindowProcW(hwnd, message, w, l),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_five_lifecycle_events_are_available_from_the_menu() {
        assert!(matches!(selected_item(SHOW_ID), Some(TrayEvent::Show)));
        assert!(matches!(selected_item(STOP_ID), Some(TrayEvent::Stop)));
        assert!(matches!(selected_item(KEYS_ID), Some(TrayEvent::OpenKeys)));
        assert!(matches!(selected_item(EXIT_ID), Some(TrayEvent::Exit)));
        assert!(selected_item(0).is_none());
        assert!(matches!(
            selected_item(QUICK_SESSION_ID),
            Some(TrayEvent::QuickSession)
        ));
        assert!(selected_item(6).is_none());
        assert!(selected_item(usize::MAX).is_none());
    }

    #[test]
    fn shell_v4_layout_separates_icon_id_and_notification_event() {
        let high = usize::from(ICON_ID) << 16;
        for event in 0..=u16::MAX {
            assert_eq!(
                shell_event(high | usize::from(event)),
                Some(u32::from(event))
            );
            assert_eq!(shell_event(usize::from(event)), None);
            assert_eq!(shell_event((2 << 16) | usize::from(event)), None);
        }
        if usize::BITS > 32 {
            assert_eq!(shell_event(1usize.checked_shl(32).unwrap() | high), None);
        }
    }
}
