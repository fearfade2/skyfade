//! Native tray bridge. A tray callback can request only these local UI actions;
//! it cannot launch commands, use an API key, or execute a desktop proposal.
use eframe::CreationContext;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
use linux::LinuxTray as NativeTray;
#[cfg(target_os = "windows")]
use windows::WindowsTray as NativeTray;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TrayEvent {
    Show = 1,
    Stop = 2,
    OpenKeys = 4,
    Exit = 8,
    QuickSession = 16,
}

/// Coalesce events rather than allowing OS event queues to grow in our UI.
pub(crate) struct Tray {
    backend: NativeTray,
    pending: Arc<AtomicU8>,
}
impl Tray {
    pub fn new(cc: &CreationContext<'_>) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        let wake_window = WakeWindow::new(cc)?;
        let pending = Arc::new(AtomicU8::new(0));
        let callback = pending.clone();
        let ctx = cc.egui_ctx.clone();
        let backend = NativeTray::new(move |event| {
            callback.fetch_or(event as u8, Ordering::Release);
            #[cfg(target_os = "windows")]
            if matches!(
                event,
                TrayEvent::Show
                    | TrayEvent::Stop
                    | TrayEvent::OpenKeys
                    | TrayEvent::Exit
                    | TrayEvent::QuickSession
            ) {
                wake_window.reveal();
            }
            ctx.request_repaint();
        })?;
        Ok(Self { backend, pending })
    }
    pub fn available(&self) -> bool {
        self.backend.available()
    }
    pub fn poll(&mut self) -> u8 {
        self.backend.pump();
        self.pending.swap(0, Ordering::AcqRel)
    }
}
pub(crate) fn fired(flags: u8, event: TrayEvent) -> bool {
    flags & event as u8 != 0
}

/// A full key chord can arrive in one frame. Match modifiers on the actual
/// press, not the final frame snapshot; AltGr+Q can be text, not Quit.
pub(crate) fn quit_shortcut(input: &eframe::egui::InputState) -> bool {
    use eframe::egui::{Event, Key, Modifiers};
    input.focused
        && input.events.iter().any(|event| match event {
            Event::Key {
                key: Key::Q,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } => modifiers.matches_exact(Modifiers::COMMAND),
            _ => false,
        })
}

// eframe 0.31.1 may stop painting a minimized HWND. A tray gesture
// restores only this app's existing root window so the queued eframe
// command can run. Never synthesize Alt or focus input.
#[cfg(target_os = "windows")]
struct WakeWindow {
    hwnd: usize,
    thread: u32,
}
#[cfg(target_os = "windows")]
impl WakeWindow {
    fn new(cc: &CreationContext<'_>) -> Result<Self, String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::{
            System::Threading::GetCurrentProcessId,
            UI::WindowsAndMessaging::GetWindowThreadProcessId,
        };
        let RawWindowHandle::Win32(raw) = cc
            .window_handle()
            .map_err(|_| "Окно приложения недоступно для трея.")?
            .as_raw()
        else {
            return Err("Не удалось определить окно приложения.".into());
        };
        let hwnd = raw.hwnd.get() as usize;
        let mut pid = 0;
        // SAFETY: this is the root HWND borrowed from the creating eframe viewport.
        let thread = unsafe { GetWindowThreadProcessId(hwnd as _, &mut pid) };
        if thread == 0 || pid != unsafe { GetCurrentProcessId() } {
            return Err("Не удалось подтвердить окно приложения.".into());
        }
        Ok(Self { hwnd, thread })
    }
    fn reveal(&self) {
        use windows_sys::Win32::{
            System::Threading::GetCurrentProcessId,
            UI::WindowsAndMessaging::{
                GetWindowThreadProcessId, IsIconic, ShowWindowAsync, SW_RESTORE,
            },
        };
        // SAFETY: handle came from our viewport; before each async show verify
        // process and GUI thread again. An HWND cannot authorize input here.
        unsafe {
            let hwnd = self.hwnd as _;
            let mut pid = 0;
            if GetWindowThreadProcessId(hwnd, &mut pid) == self.thread
                && pid == GetCurrentProcessId()
                && IsIconic(hwnd) != 0
            {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
        }
    }
}
