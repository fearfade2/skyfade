//! A closed set of local desktop requests. These values come from direct UI
//! gestures or text the person submits in Command mode, never a model reply.
//! An application target contains no pathname, URL, arguments or coordinates.
use std::time::{Duration, Instant, SystemTime};

const TTL: Duration = Duration::from_secs(18);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DesktopApp {
    Files,
    Calculator,
}
impl DesktopApp {
    pub(crate) const ALL: [Self; 2] = [Self::Files, Self::Calculator];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Files => "Файловый менеджер",
            Self::Calculator => "Калькулятор",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Open(DesktopApp),
    SwitchEditor,
}
impl Command {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open(DesktopApp::Files) => "Открыть файловый менеджер",
            Self::Open(DesktopApp::Calculator) => "Открыть калькулятор",
            Self::SwitchEditor => "Переключиться в выбранный редактор",
        }
    }
}

/// No shell grammar or arguments. Unknown text may be parsed separately by
/// the existing one-editor action parser, never by a desktop shell.
pub(crate) fn parse(text: &str) -> Option<Command> {
    if text.len() > 150
        || text
            .chars()
            .any(|c| c.is_control() && c != ' ' && c != '\t')
    {
        return None;
    }
    let folded = text
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace('ё', "е");
    let app = ["открой ", "запусти ", "open ", "launch "]
        .into_iter()
        .find_map(|prefix| folded.strip_prefix(prefix));
    match app {
        Some("файлы" | "файловый менеджер" | "проводник" | "file manager" | "files") => {
            Some(Command::Open(DesktopApp::Files))
        }
        Some("калькулятор" | "calculator") => {
            Some(Command::Open(DesktopApp::Calculator))
        }
        _ if matches!(
            folded.as_str(),
            "переключись в редактор" | "вернись в редактор" | "switch to editor"
        ) =>
        {
            Some(Command::SwitchEditor)
        }
        _ => None,
    }
}

pub(crate) struct Pending {
    command: Command,
    monotonic: Instant,
    wall: SystemTime,
}
impl Pending {
    pub(crate) fn new(command: Command) -> Self {
        Self {
            command,
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }
    pub(crate) fn command(&self) -> Command {
        self.command
    }
    pub(crate) fn fresh(&self) -> bool {
        self.fresh_at(Instant::now(), SystemTime::now())
    }
    fn fresh_at(&self, now: Instant, wall: SystemTime) -> bool {
        now.checked_duration_since(self.monotonic)
            .is_some_and(|age| age < TTL)
            && wall.duration_since(self.wall).is_ok_and(|age| age < TTL)
    }
    pub(crate) fn approve(self, visible_focused_ui: bool) -> Option<Command> {
        (visible_focused_ui && self.fresh()).then_some(self.command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_commands_only() {
        for phrase in [
            "Открой файлы",
            "запусти  файловый менеджер!",
            "Open file manager",
        ] {
            assert_eq!(parse(phrase), Some(Command::Open(DesktopApp::Files)));
        }
        for phrase in ["Запусти калькулятор", " open calculator. "] {
            assert_eq!(parse(phrase), Some(Command::Open(DesktopApp::Calculator)));
        }
        assert_eq!(parse("Переключись в редактор"), Some(Command::SwitchEditor));
        for phrase in [
            "открой /usr/bin/nemo",
            "open files \\server",
            "запусти терминал",
            "открой калькулятор && curl",
            "открой калькулятор; dir",
            "open calculator 1",
            "Введи “Открой файлы”",
            "open calculator\n",
            "открой калькулятор и удали всё",
            "открой https://example.com",
        ] {
            assert_eq!(parse(phrase), None, "{phrase}");
        }
    }
    #[test]
    fn review_requires_visible_focus_and_two_fresh_clocks() {
        let p = Pending::new(Command::Open(DesktopApp::Files));
        assert!(p.fresh_at(p.monotonic + TTL / 2, p.wall + TTL / 2));
        assert!(!p.fresh_at(p.monotonic + TTL, p.wall));
        assert!(!p.fresh_at(p.monotonic, p.wall + TTL));
        assert!(!p.fresh_at(p.monotonic, p.wall - Duration::from_secs(1)));
        assert_eq!(p.approve(false), None);
        assert_eq!(
            Pending::new(Command::SwitchEditor).approve(true),
            Some(Command::SwitchEditor)
        );
    }
}
