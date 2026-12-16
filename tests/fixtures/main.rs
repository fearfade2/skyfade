//! A separate benign native window used to try one approved action.
//! Nothing typed here is saved. The optional test log reports lengths only.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

fn main() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::run();
    #[cfg(target_os = "windows")]
    return windows::run();
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    Err("Тестовое окно доступно только на Windows и Linux.".to_string())
}
