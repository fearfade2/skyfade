//! XApp accepts a theme name or an absolute path, not PNG bytes. Bypass
//! themes on Cinnamon: the desktop launcher icon and status icon are distinct.
use crate::theme::{read_config, write_config};
use std::ffi::CString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const LOGO: &[u8] = include_bytes!("../ui/assets/skyfade.png");

pub(super) fn resolve() -> Option<CString> {
    let packaged = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("skyfade.png")));
    let env = |name| std::env::var_os(name).map(PathBuf::from);
    let bases = [
        env("XDG_RUNTIME_DIR").filter(|p| p.is_dir()),
        env("XDG_CACHE_HOME"),
        env("HOME").map(|p| p.join(".cache")),
    ];
    resolve_in(packaged.as_deref(), bases.into_iter().flatten())
}

/// Use the packaged companion only if it matches the embedded icon exactly.
/// A bare executable uses its own private, same-user cache. A read-only
/// filesystem or unsupported filename must not strand the app without a tray.
fn resolve_in(packaged: Option<&Path>, bases: impl Iterator<Item = PathBuf>) -> Option<CString> {
    if let Some(icon) = packaged.and_then(|p| verified(p, false)) {
        return Some(icon);
    }
    bases
        .filter(|root| root.is_absolute())
        .find_map(|root| verified(&root.join("skyfade/tray-v1.png"), true))
}

fn verified(path: &Path, create: bool) -> Option<CString> {
    let name = path.to_str()?;
    // Cinnamon treats any "symbolic" path as a monochrome theme name.
    if !path.is_absolute() || name.contains("symbolic") || name.chars().any(char::is_control) {
        return None;
    }
    let bytes = || read_config(path, LOGO.len() as u64);
    match bytes() {
        Ok(data) if data == LOGO => {}
        Err(e) if create && e.kind() == ErrorKind::NotFound => {
            write_config(path, LOGO).ok()?;
            if bytes().ok()? != LOGO {
                return None;
            }
        }
        // Never overwrite unknown, nonregular or symlinked files.
        _ => return None,
    }
    CString::new(name).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, PermissionsExt},
    };

    #[test]
    fn deployed_and_standalone_trays_use_the_supplied_red_cat() {
        assert_eq!(LOGO, include_bytes!("../../packaging/okno.png"));
        let root = std::env::temp_dir().join(format!("skyfade-cat-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let package = root.join("skyfade.png");
        let runtime = root.join("Панель с пробелами");
        let p = runtime.join("skyfade/tray-v1.png");
        let choices = || resolve_in(Some(&package), std::iter::once(runtime.clone()));
        fs::write(&package, LOGO).unwrap();
        assert_eq!(
            choices().unwrap().to_str().unwrap(),
            package.to_str().unwrap()
        );
        assert!(!p.exists());
        fs::write(&package, b"unrelated").unwrap();
        assert_eq!(choices().unwrap().to_str().unwrap(), p.to_str().unwrap());
        assert_eq!(fs::read(&p).unwrap(), LOGO);
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o077, 0);
        let before = fs::metadata(&p).unwrap().modified().unwrap();
        assert!(choices().is_some());
        assert_eq!(fs::metadata(&p).unwrap().modified().unwrap(), before);
        fs::write(&p, b"leave it alone").unwrap();
        assert!(choices().is_none());
        assert_eq!(fs::read(&p).unwrap(), b"leave it alone");
        fs::remove_file(&p).unwrap();
        symlink(&package, &p).unwrap();
        assert!(choices().is_none());
        assert_eq!(fs::read(&package).unwrap(), b"unrelated");
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn unsafe_or_unresolvable_icon_paths_use_the_generic_fallback() {
        assert!(resolve_in(None, std::iter::empty()).is_none());
        assert!(resolve_in(None, std::iter::once(PathBuf::from("relative"))).is_none());
        assert!(verified(Path::new("/tmp/skyfade-symbolic/tray.png"), true).is_none());
        assert!(verified(Path::new("/tmp/skyfade-\n/tray.png"), true).is_none());
    }
}
