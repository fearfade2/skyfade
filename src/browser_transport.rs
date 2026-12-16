//! Platform entry points. Opening this module or checking availability never
//! attaches to an existing browser. The subprocess starts only on confirmation.
use crate::browser_session::BrowserSession;
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "linux")]
#[path = "browser_linux.rs"]
mod linux;
#[cfg(target_os = "windows")]
#[path = "browser_windows.rs"]
mod windows;

pub(crate) fn available() -> bool {
    #[cfg(target_os = "linux")]
    return linux::available();
    #[cfg(target_os = "windows")]
    return windows::available();
}

pub(crate) fn start(cancel: &AtomicBool) -> Result<BrowserSession, String> {
    #[cfg(target_os = "linux")]
    let transport = linux::launch(cancel)?;
    #[cfg(target_os = "windows")]
    let transport = windows::launch(
        std::time::Instant::now() + std::time::Duration::from_secs(8),
        cancel,
    )?;
    BrowserSession::start(transport, cancel)
}
