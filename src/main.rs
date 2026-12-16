#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(feature = "gui")]
mod agent;
#[cfg(feature = "gui")]
mod app_catalog;
#[cfg(feature = "browser")]
mod browser_session;
#[cfg(feature = "browser")]
mod browser_transport;
#[cfg(feature = "gui")]
mod chat;
mod core;
#[cfg(feature = "gui")]
mod desktop_commands;
#[cfg(feature = "remote-providers")]
// Unit UI tests inject an in-memory vault; never invoke real key writes there.
#[cfg_attr(test, allow(dead_code))]
mod keyring;
#[cfg(feature = "gui")]
mod live_preview;
mod planner;
#[cfg(feature = "remote-providers")]
mod provider_store;
#[cfg(feature = "remote-providers")]
mod providers;
#[cfg(feature = "gui")]
mod theme;
#[cfg(feature = "gui")]
mod tray;
mod types;
#[cfg(feature = "gui")]
mod ui;
#[cfg(feature = "gui")]
mod vision;
#[cfg(feature = "voice")]
mod voice;
#[cfg(not(feature = "voice"))]
mod voice {
    pub fn status() -> Result<String, String> {
        Err("Эта сборка работает без микрофона.".into())
    }
    pub fn progress() -> &'static str {
        "Микрофон недоступен"
    }
    pub fn listen(_: &std::sync::atomic::AtomicBool) -> Result<String, String> {
        status()
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(all(test, not(target_os = "windows")))]
#[path = "windows.rs"]
mod windows_portable;

#[cfg(target_os = "linux")]
pub(crate) use linux as platform;
#[cfg(target_os = "windows")]
pub(crate) use windows as platform;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
compile_error!("Supported desktop targets: Windows and Linux");

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("skyfade {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("skyfade {}\n  --agent      ИИ-агент рабочего стола (по умолчанию)\n  --classic    Чат и редактор\n  --demo       Изолированный демонстрационный режим без захвата и ввода\n  --version    Версия приложения\n  --help       Справка\nБез аргументов запускается обычное окно приложения.", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let demo = match args.as_slice() {
        [] => false,
        [arg] if arg == "--classic" || arg == "--agent" => false,
        [arg] if arg == "--demo" => true,
        _ => return Err("Неизвестный параметр. Используйте --help.".into()),
    };
    #[cfg(feature = "gui")]
    {
        let _instance = if demo {
            None
        } else {
            Some(theme::lock_instance().inspect_err(|_message| {
                #[cfg(target_os = "windows")]
                show_startup_error(_message);
            })?)
        };
        ui::launch(demo, !demo && !args.iter().any(|a| a == "--classic")).map_err(|detail| {
            let lower = detail.to_ascii_lowercase();
            let message = if lower.contains("display")
                || lower.contains("wayland")
                || lower.contains("x11")
            {
                "Не удалось открыть интерфейс. Запустите «skyfade» из графического сеанса."
            } else {
                "Не удалось запустить интерфейс. Проверьте драйвер графики и поддержку OpenGL."
            };
            #[cfg(target_os = "windows")]
            show_startup_error(message);
            message.into()
        })
    }
    #[cfg(not(feature = "gui"))]
    {
        let _ = demo;
        Err("Этот тестовый бинарник собран без графического интерфейса.".into())
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skyfade: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(all(target_os = "windows", feature = "gui"))]
fn show_startup_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "skyfade".encode_utf16().chain([0]).collect();
    // Only controlled application text and a null owner are passed.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}
