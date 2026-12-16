//! Local appearance settings. This file format contains colors and names only,
//! never chat, screen, microphone, targets, credentials, or model settings.
use eframe::egui;
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_BYTES: u64 = 16_384;
const MAX_THEMES: usize = 16;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

pub type Rgb = [u8; 3];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    #[default]
    System,
    Dark,
    Light,
    Contrast,
}

impl Choice {
    pub const ALL: [Self; 4] = [Self::System, Self::Dark, Self::Light, Self::Contrast];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Системная",
            Self::Dark => "Тёмная",
            Self::Light => "Светлая",
            Self::Contrast => "Контрастная",
        }
    }

    pub fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Dark | Self::Contrast => egui::ThemePreference::Dark,
            Self::Light => egui::ThemePreference::Light,
        }
    }

    pub fn resolve(self, system: Option<egui::Theme>) -> egui::Theme {
        match self {
            Self::System => system.unwrap_or(egui::Theme::Dark),
            Self::Dark | Self::Contrast => egui::Theme::Dark,
            Self::Light => egui::Theme::Light,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Contrast => "contrast",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomTheme {
    pub name: String,
    pub background: Rgb,
    pub surface: Rgb,
    pub text: Rgb,
    pub accent: Rgb,
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            name: "Моя тема".into(),
            background: [23, 24, 35],
            surface: [34, 37, 53],
            text: [230, 235, 250],
            accent: [173, 166, 255],
        }
    }
}

fn lum(color: Rgb) -> f64 {
    let v = |n: u8| {
        let c = f64::from(n) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * v(color[0]) + 0.7152 * v(color[1]) + 0.0722 * v(color[2])
}

impl CustomTheme {
    pub fn contrast(&self) -> f64 {
        let t = lum(self.text);
        [lum(self.background), lum(self.surface)]
            .into_iter()
            .map(|b| (t.max(b) + 0.05) / (t.min(b) + 0.05))
            .fold(f64::INFINITY, f64::min)
    }

    fn normalize(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty()
            || self.name.chars().count() > 30
            || self.name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
            })
        {
            return Err("Название темы должно содержать от 1 до 30 обычных символов.".into());
        }
        if self.contrast() < 3.0 {
            return Err("Текст сливается с фоном. Сделайте текст светлее или темнее.".into());
        }
        Ok(())
    }

    /// Small portable profile string. Never includes app state, user paths or history.
    pub fn to_profile_json(&self) -> Result<String, String> {
        let mut profile = self.clone();
        profile.normalize()?;
        serde_json::to_string_pretty(&json!({"skyfade-theme":1, "palette":profile.encode()}))
            .map_err(|_| "Не удалось экспортировать тему.".into())
    }

    pub fn from_profile_json(input: &str) -> Result<Self, String> {
        let invalid = "Это не тема skyfade или её цвета и название недопустимы.";
        if input.len() > 2048 {
            return Err(invalid.into());
        }
        let root: Value = serde_json::from_str(input).map_err(|_| invalid)?;
        if root.get("skyfade-theme").and_then(Value::as_u64) != Some(1) {
            return Err(invalid.into());
        }
        let profile = root.get("palette").and_then(Self::decode).ok_or(invalid)?;
        Ok(profile)
    }

    fn encode(&self) -> Value {
        json!({"name":self.name, "background":self.background, "surface":self.surface,
               "text":self.text, "accent":self.accent})
    }

    fn decode(value: &Value) -> Option<Self> {
        let color = |k: &str| {
            let a = value.get(k)?.as_array()?;
            if a.len() != 3 {
                return None;
            }
            let byte = |index: usize| u8::try_from(a[index].as_u64()?).ok();
            Some([byte(0)?, byte(1)?, byte(2)?])
        };
        let mut t = Self {
            name: value.get("name")?.as_str()?.into(),
            background: color("background")?,
            surface: color("surface")?,
            text: color("text")?,
            accent: color("accent")?,
        };
        t.normalize().ok()?;
        Some(t)
    }
}

#[derive(Default, Clone, Debug, Eq, PartialEq)]
pub struct ThemeBank {
    pub choice: Choice,
    pub reduced_motion: bool,
    selected: Option<String>,
    themes: Vec<CustomTheme>,
}

impl ThemeBank {
    pub fn load() -> Self {
        config_file()
            .and_then(|path| Self::read_from(&path).ok())
            .unwrap_or_default()
    }

    pub fn active(&self) -> Option<&CustomTheme> {
        let name = self.selected.as_deref()?;
        self.themes.iter().find(|t| t.name == name)
    }

    pub fn themes(&self) -> &[CustomTheme] {
        &self.themes
    }

    pub fn select_preset(&mut self, choice: Choice) {
        self.choice = choice;
        self.selected = None;
    }

    pub fn select_custom(&mut self, name: &str) -> bool {
        if self.themes.iter().any(|theme| theme.name == name) {
            self.selected = Some(name.to_string());
            true
        } else {
            false
        }
    }

    pub fn upsert(&mut self, mut theme: CustomTheme) -> Result<(), String> {
        theme.normalize()?;
        let name = theme.name.clone();
        if let Some(old) = self.themes.iter_mut().find(|old| old.name == name) {
            *old = theme;
        } else {
            if self.themes.len() >= MAX_THEMES {
                return Err("Сохранено 16 тем. Удалите одну, чтобы добавить новую.".into());
            }
            self.themes.push(theme);
        }
        self.selected = Some(name);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let n = self.themes.len();
        self.themes.retain(|t| t.name != name);
        if self.selected.as_deref() == Some(name) {
            self.selected = None;
        }
        self.themes.len() != n
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_file().ok_or("Папка пользовательских настроек недоступна.")?;
        self.write_to(&path).map_err(|_| {
            "Не удалось сохранить тему. До закрытия приложения она останется доступной.".into()
        })
    }

    fn read_from(path: &Path) -> io::Result<Self> {
        let bytes = read_config(path, MAX_BYTES)?;
        let root: Value = serde_json::from_slice(&bytes)?;
        if root.get("version").and_then(Value::as_u64) != Some(1) {
            return Err(io::Error::other("unrecognized preference version"));
        }
        let choice = Choice::ALL
            .into_iter()
            .find(|c| Some(c.key()) == root.get("preset").and_then(Value::as_str))
            .unwrap_or_default();
        let mut bank = Self {
            choice,
            reduced_motion: root
                .get("reduced_motion")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ..Self::default()
        };
        if let Some(list) = root.get("custom").and_then(Value::as_array) {
            for serialized in list.iter().take(MAX_THEMES) {
                if let Some(t) = CustomTheme::decode(serialized) {
                    let _ = bank.upsert(t);
                }
            }
        }
        bank.selected = None;
        if let Some(name) = root.get("selected").and_then(Value::as_str) {
            bank.select_custom(name);
        }
        Ok(bank)
    }

    fn write_to(&self, path: &Path) -> io::Result<()> {
        let data = json!({"version":1,"preset":self.choice.key(),"selected":self.selected,"reduced_motion":self.reduced_motion,
                          "custom":self.themes.iter().map(CustomTheme::encode).collect::<Vec<_>>()});
        let bytes = serde_json::to_vec_pretty(&data)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("theme file too large"));
        }
        write_config(path, &bytes)
    }
}

pub(crate) fn read_config(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    verify_regular(path)?;
    if let Some(parent) = path.parent() {
        verify_directory(parent)?;
    }
    let mut bytes = vec![];
    File::open(path)?
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::other("settings file too large"));
    }
    Ok(bytes)
}

pub(crate) fn write_config(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    ensure_settings_directory(parent)?;
    match verify_regular(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let mut scratch = None;
    for _ in 0..16 {
        let index = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let name = parent.join(format!(".theme-{}-{index}.tmp", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&name) {
            Ok(f) => {
                scratch = Some((name, f));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    let (temp, mut file) = scratch.ok_or_else(|| io::Error::other("theme staging unavailable"))?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn ensure_settings_directory(parent: &Path) -> io::Result<()> {
    match verify_directory(parent) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(grandparent) = parent.parent() {
                fs::create_dir_all(grandparent)?;
            }
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(parent) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            };
            verify_directory(parent)?;
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

/// Keep the same inode locked for the process lifetime, including when hidden.
/// The empty file contains no data and deliberately survives process exit.
pub(crate) fn lock_instance() -> Result<File, String> {
    let unavailable = "Не удалось открыть папку skyfade для блокировки второго экземпляра.";
    let dir = settings_dir().ok_or(unavailable)?;
    ensure_settings_directory(&dir).map_err(|_| unavailable)?;
    let path = dir.join(".instance");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            verify_regular(&path).map_err(|_| unavailable)?;
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|_| unavailable)?
        }
        Err(_) => return Err(unavailable.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err("skyfade уже запущен. Откройте его окно или значок в области уведомлений.".into())
        }
        Err(std::fs::TryLockError::Error(_)) => Err(unavailable.into()),
    }
}

fn absolute_env(key: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(key)?);
    path.is_absolute().then_some(path)
}

fn config_file() -> Option<PathBuf> {
    settings_dir().map(|path| path.join("themes.json"))
}

pub(crate) fn settings_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    let base = absolute_env("XDG_CONFIG_HOME")
        .or_else(|| absolute_env("HOME").map(|p| p.join(".config")))?;
    #[cfg(target_os = "windows")]
    let base = absolute_env("LOCALAPPDATA")?;
    Some(base.join("Skyfade"))
}

fn verify_regular(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.file_type().is_file() {
        Ok(())
    } else {
        Err(io::Error::other("non-regular theme location"))
    }
}

fn verify_directory(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.file_type().is_dir() {
        Ok(())
    } else {
        Err(io::Error::other("non-directory theme parent"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sandbox() -> PathBuf {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("okno-theme-test-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn named_theme_roundtrip_reset_and_preset_preference() {
        let root = sandbox();
        let path = root.join("created").join("themes.json");
        let mut original = ThemeBank::default();
        original.select_preset(Choice::Light);
        original.reduced_motion = true;
        original
            .upsert(CustomTheme {
                name: " Тихий вечер ".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(original.active().unwrap().name, "Тихий вечер");
        original.write_to(&path).unwrap();
        assert_eq!(original, ThemeBank::read_from(&path).unwrap());
        assert!(original.remove("Тихий вечер"));
        assert!(original.active().is_none());
        original.write_to(&path).unwrap();
        assert_eq!(ThemeBank::read_from(&path).unwrap().choice, Choice::Light);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_palette_and_invisible_name_rejected() {
        let mut bank = ThemeBank::default();
        let t = CustomTheme::default();
        assert!(bank
            .upsert(CustomTheme {
                text: t.background,
                ..t.clone()
            })
            .is_err());
        assert!(bank
            .upsert(CustomTheme {
                name: "Unsafe\u{202e}name".into(),
                ..t
            })
            .is_err());
        assert!(bank.themes().is_empty());
    }

    #[test]
    fn n_appearance_profiles_and_replace_are_bounded() {
        let mut bank = ThemeBank::default();
        for n in 0..MAX_THEMES {
            bank.upsert(CustomTheme {
                name: format!("Тема {n}"),
                ..Default::default()
            })
            .unwrap();
        }
        assert!(bank.upsert(CustomTheme::default()).is_err());
        assert!(bank
            .upsert(CustomTheme {
                name: "Тема 0".into(),
                ..Default::default()
            })
            .is_ok());
        assert_eq!(bank.themes().len(), MAX_THEMES);
        assert!(bank.select_custom("Тема 3"));
        bank.select_preset(Choice::Contrast);
        assert!(bank.active().is_none());
    }

    #[test]
    fn portable_profile_only_contains_theme_data() {
        let theme = CustomTheme::default();
        let exported = theme.to_profile_json().unwrap();
        assert_eq!(CustomTheme::from_profile_json(&exported).unwrap(), theme);
        assert!(CustomTheme::from_profile_json(&"1".repeat(2050)).is_err());
        assert!(CustomTheme::from_profile_json(r#"{ "version":1,"private_chat":[] }"#).is_err());
        assert!(!exported.contains("chat"));
    }

    #[cfg(unix)]
    #[test]
    fn does_not_read_or_write_through_symlink() {
        use std::os::unix::fs::symlink;
        let root = sandbox();
        let unrelated = root.join("other.txt");
        fs::write(&unrelated, b"unchanged").unwrap();
        let p = root.join("themes.json");
        symlink(&unrelated, &p).unwrap();
        assert!(ThemeBank::default().write_to(&p).is_err());
        assert!(ThemeBank::read_from(&p).is_err());
        assert_eq!(fs::read(unrelated).unwrap(), b"unchanged");
        fs::remove_dir_all(root).unwrap();
    }
}
