//! Explicit native launch for two built-in user commands. No file, URI,
//! shell, provider/model or program-argument surface.
use super::{
    launch_uid, session_display, spawn_known_program, trusted_launch_program, Fallible, X,
};
use crate::desktop_commands::DesktopApp;
use std::{path::Path, sync::atomic::AtomicBool};
use x11rb::protocol::xproto::{ConnectionExt as _, MapState, WindowClass};

fn native_app(app: DesktopApp) -> (&'static Path, &'static str, &'static AtomicBool) {
    static FILES: AtomicBool = AtomicBool::new(false);
    static CALC: AtomicBool = AtomicBool::new(false);
    match app {
        DesktopApp::Files => (Path::new("/usr/bin/nemo"), "Файлы", &FILES),
        DesktopApp::Calculator => (Path::new("/usr/bin/gnome-calculator"), "Калькулятор", &CALC),
    }
}

pub(crate) fn control_available(app: DesktopApp) -> bool {
    let (program, _, _) = native_app(app);
    session_display().is_ok() && launch_uid().is_some() && trusted_launch_program(program)
}

/// UI calls only after approving this exact built-in action. Check the
/// actual focused skyfade toplevel again immediately before launching.
pub(crate) fn control_open(app: DesktopApp) -> Fallible<()> {
    let (program, label, slot) = native_app(app);
    if !control_available(app) {
        return Err(format!(
            "{label}: поддерживаемое приложение в этом сеансе не найдено."
        ));
    }
    let x = X::connect()?;
    let source = x.activation_source()?;
    spawn_known_program(program, label, slot, || {
        let w = x.activation_source()?;
        let visible =
            x.c.get_window_attributes(w)
                .map_err(super::x_error)?
                .reply()
                .map_err(super::x_error)?;
        if w != source
            || visible.map_state != MapState::VIEWABLE
            || visible.override_redirect
            || visible.class != WindowClass::INPUT_OUTPUT
        {
            return Err("Открытие отменено: окно skyfade больше не в фокусе.".into());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_programs_only_and_independent_slots() {
        let (files, _, a) = native_app(DesktopApp::Files);
        let (calc, _, b) = native_app(DesktopApp::Calculator);
        assert!(files.is_absolute() && calc.is_absolute());
        assert_eq!(files.as_os_str(), "/usr/bin/nemo");
        assert_eq!(calc.as_os_str(), "/usr/bin/gnome-calculator");
        assert!(!std::ptr::eq(a, b));
    }
}
