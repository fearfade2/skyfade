//! Only visual and layout choices. No model, task, permission or credential data.
use crate::theme::{read_config, settings_dir, write_config};
use serde_json::{json, Value};
use std::{io, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DisplayPrefs {
    pub(super) start_in_composer: bool,
    pub(super) inspector: usize,
    pub(super) show_recents: bool,
    pub(super) stay_in_tray: bool,
    pub(super) show_examples: bool,
    pub(super) reduced: bool,
    pub(super) accent: [u8; 3],
}

impl Default for DisplayPrefs {
    fn default() -> Self {
        Self {
            start_in_composer: false,
            inspector: 0,
            show_recents: true,
            stay_in_tray: true,
            show_examples: true,
            reduced: false,
            accent: [147, 145, 236],
        }
    }
}

impl DisplayPrefs {
    const NAME: &str = "desktop-display.json";

    pub(super) fn load() -> Self {
        settings_dir()
            .and_then(|path| Self::read(&path.join(Self::NAME)).ok())
            .unwrap_or_default()
    }

    pub(super) fn save(self) -> io::Result<()> {
        let path = settings_dir().ok_or_else(|| io::Error::other("missing settings directory"))?;
        self.write(&path.join(Self::NAME))
    }

    fn from_value(v: Value) -> Option<Self> {
        (v.get("version")?.as_u64()? == 1).then(|| {
            let mode = v.get("inspector").and_then(Value::as_u64).unwrap_or(0);
            let accent = v.get("accent").and_then(|x| {
                let a = x.as_array()?;
                if a.len() != 3 {
                    return None;
                }
                let byte = |i: usize| u8::try_from(a[i].as_u64()?).ok();
                let c = [byte(0)?, byte(1)?, byte(2)?];
                readable(c).then_some(c)
            });
            Self {
                start_in_composer: v
                    .get("start_in_composer")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                inspector: if mode <= 2 { mode as usize } else { 0 },
                show_recents: v
                    .get("show_recents")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                show_examples: v
                    .get("show_examples")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                stay_in_tray: v
                    .get("stay_in_tray")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                reduced: v
                    .get("reduced_motion")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                accent: accent.unwrap_or(Self::default().accent),
            }
        })
    }

    fn read(path: &Path) -> io::Result<Self> {
        let bytes = read_config(path, 1024)?;
        Self::from_value(serde_json::from_slice(&bytes)?)
            .ok_or_else(|| io::Error::other("unrecognized preference file"))
    }

    fn write(self, path: &Path) -> io::Result<()> {
        let data = json!({"version":1,"start_in_composer":self.start_in_composer,
            "inspector":self.inspector,"show_recents":self.show_recents,"show_examples":self.show_examples,
            "reduced_motion":self.reduced,"stay_in_tray":self.stay_in_tray,"accent":self.accent});
        write_config(path, &serde_json::to_vec_pretty(&data)?)
    }
}

pub(super) fn luminance(rgb: [u8; 3]) -> f32 {
    let v = |c: u8| {
        let x = f32::from(c) / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * v(rgb[0]) + 0.7152 * v(rgb[1]) + 0.0722 * v(rgb[2])
}

// Preserve colors saved by earlier versions. Contrast on cards is handled by the display surface.
fn readable(rgb: [u8; 3]) -> bool {
    luminance(rgb) >= 0.25
}

pub(super) fn parse_accent(input: &str) -> Option<[u8; 3]> {
    let s = input.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i| u8::from_str_radix(&s[i..i + 2], 16).ok();
    let c = [byte(0)?, byte(2)?, byte(4)?];
    readable(c).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_color_and_config_version() {
        assert_eq!(parse_accent("#A8D8FF"), Some([168, 216, 255]));
        for a in ["#111111", "а8d8ff", "#oops", "+FFFFF"] {
            assert_eq!(parse_accent(a), None);
        }
        assert!(DisplayPrefs::from_value(json!({"version":2})).is_none());
        assert_eq!(
            DisplayPrefs::from_value(json!({"version":1,"inspector":255,
            "accent":[0,0,0],"provider":"ignored"})),
            Some(DisplayPrefs::default())
        );
    }

    #[test]
    fn roundtrip_only_layout_and_appearance() {
        let root =
            std::env::temp_dir().join(format!("skyfade-display-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join(DisplayPrefs::NAME);
        let mut p = DisplayPrefs {
            start_in_composer: true,
            inspector: 2,
            reduced: true,
            accent: [168, 216, 255],
            ..DisplayPrefs::default()
        };
        p.write(&path).unwrap();
        assert_eq!(DisplayPrefs::read(&path).unwrap(), p);
        p.show_examples = false;
        p.write(&path).unwrap();
        assert_eq!(DisplayPrefs::read(&path).unwrap(), p);
        std::fs::remove_dir_all(root).unwrap();
    }
}
