//! Explicitly saved, local, text-only task templates. Opening the application,
//! typing, reviewing or repeating a task never creates or updates this file.
use crate::{
    chat::checked_len,
    theme::{read_config, write_config},
};
use serde_json::{json, Value};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const MAX_TEMPLATES: usize = 24;
const MAX_FILE: u64 = 96 * 1024;
const FILE: &str = "desktop-favorites.json";
const INVALID: &str = "Не удалось открыть «Избранное». Файл не изменён.";
const IO: &str = "Не удалось сохранить шаблоны. Проверьте доступ к папке настроек.";
const CHANGED: &str = "Файл изменился. Откройте «Избранное» ещё раз.";
const SECRET: &str = "Уберите ключ, пароль или токен из названия и текста.";
pub(super) const TITLE_LIMIT: usize = 56;
pub(super) const PROMPT_LIMIT: usize = 700;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Template {
    pub(super) title: String,
    pub(super) text: String,
    /// Restrict this task to one read-only frame. Never persist an approval,
    /// target, action, provider, transcript or navigation scope.
    pub(super) observe_only: bool,
}

impl Default for Template {
    fn default() -> Self {
        Self {
            title: String::new(),
            text: String::new(),
            observe_only: true,
        }
    }
}

impl Template {
    pub(super) fn from_draft(text: &str, keys: &[&str]) -> Result<Self, &'static str> {
        // Never derive a clipped title from a suspected credential: even if
        // the user removes it from the body, that prefix would survive.
        if contains_secret(text, keys) {
            return Err(SECRET);
        }
        let item = Self::for_prompt(text.to_owned());
        item.validate(keys)?;
        Ok(item)
    }

    fn for_prompt(text: String) -> Self {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut chars = line.chars();
        let mut title: String = chars.by_ref().take(TITLE_LIMIT - 1).collect();
        if chars.next().is_some() {
            title.push('…');
        }
        Self {
            title,
            text,
            observe_only: true,
        }
    }

    pub(super) fn matches(&self, query: &str) -> bool {
        let norm = |s: &str| s.to_lowercase().replace('ё', "е");
        let text = norm(&format!("{} {}", self.title, self.text));
        norm(query)
            .split_whitespace()
            .all(|word| text.contains(word))
    }

    fn validate(&self, keys: &[&str]) -> Result<(), &'static str> {
        if checked_len(&self.title, TITLE_LIMIT).is_err()
            || self.title.contains(['\t', '\n', '\r'])
            || self.title.trim() != self.title
        {
            return Err("Напишите название в одну строку, до 56 символов.");
        }
        if checked_len(&self.text, PROMPT_LIMIT).is_err() {
            return Err("Введите текст задачи без скрытых символов, до 700 знаков.");
        }
        let fields = [self.title.as_str(), self.text.as_str()];
        if fields.iter().any(|field| contains_secret(field, keys)) {
            return Err(SECRET);
        }
        Ok(())
    }
}

fn contains_secret(text: &str, keys: &[&str]) -> bool {
    looks_sensitive(text)
        || keys
            .iter()
            .any(|key| !key.is_empty() && text.contains(*key))
}

/// Catch common accidental credential pastes. These heuristics complement
/// explicit confirmation and exact comparisons against the in-memory API keys.
/// This local text file is not a vault and cannot sanitize arbitrary secrets.
fn looks_sensitive(s: &str) -> bool {
    let lower = s.to_lowercase();
    let starts = [
        "glpat-",
        "sk-",
        "ghp_",
        "github_pat_",
        "aiza",
        "xoxb-",
        "xoxp-",
        "akia",
    ];
    if lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
        .any(|token| {
            starts
                .iter()
                .any(|p| token.starts_with(p) && token.len() >= p.len() + 8)
        })
    {
        return true;
    }
    let flat = lower.replace([' ', '\t', '"', '\''], "");
    [
        "authorization:",
        "bearer:",
        "apikey=",
        "api-key=",
        "api_key=",
        "apikey:",
        "api-key:",
        "api_key:",
        "access_token=",
        "token=",
        "token:",
        "password:",
        "пароль=",
        "пароль:",
        "токен:",
        "токен=",
        "api-ключ:",
        "api-ключ=",
        "ключapi:",
        "ключapi=",
        "апи-ключ:",
        "апи-ключ=",
        "-----beginrsaprivatekey-----",
        "-----beginopensshprivatekey-----",
        "password=",
        "-----beginprivatekey-----",
    ]
    .iter()
    .any(|prefix| flat.contains(prefix))
        || lower.split_whitespace().any(|word| {
            word == "bearer"
                || (word.starts_with("eyj") && word.len() > 25 && word.matches('.').count() == 2)
        })
}

#[derive(Default)]
pub(super) struct Book {
    items: Vec<Template>,
    path: Option<PathBuf>,
    blocked: bool,
}

impl Book {
    /// Lazily open on an explicit Favorites gesture, not at every GUI frame.
    pub(super) fn open() -> Self {
        #[cfg(not(test))]
        {
            let path = crate::theme::settings_dir().map(|dir| dir.join(FILE));
            if let Some(path) = path {
                return Self::from_path(path);
            }
            Self {
                blocked: true,
                ..Self::default()
            }
        }
        #[cfg(test)]
        {
            // Unit tests never touch live preferences. Persistence tests
            // explicitly inject an isolated directory using from_path.
            Self::default()
        }
    }

    fn from_path(path: PathBuf) -> Self {
        match Self::read(&path) {
            Ok(items) => Self {
                items,
                path: Some(path),
                blocked: false,
            },
            Err(_) => Self {
                path: Some(path),
                blocked: true,
                ..Self::default()
            },
        }
    }

    pub(super) fn error(&self) -> Option<&'static str> {
        self.blocked.then_some(INVALID)
    }

    pub(super) fn items(&self) -> &[Template] {
        &self.items
    }

    pub(super) fn full(&self) -> bool {
        self.items.len() >= MAX_TEMPLATES
    }

    fn read(path: &Path) -> Result<Vec<Template>, &'static str> {
        let bytes = match read_config(path, MAX_FILE) {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(INVALID),
        };
        let root: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if root.as_object().ok_or(INVALID)?.len() != 2 || root["version"].as_u64() != Some(1) {
            return Err(INVALID);
        }
        let array = root["templates"].as_array().ok_or(INVALID)?;
        if array.len() > MAX_TEMPLATES {
            return Err(INVALID);
        }
        let mut items = Vec::with_capacity(array.len());
        for v in array {
            if v.as_object().ok_or(INVALID)?.len() != 3 {
                return Err(INVALID);
            }
            let item = Template {
                title: v["title"].as_str().ok_or(INVALID)?.into(),
                text: v["text"].as_str().ok_or(INVALID)?.into(),
                observe_only: v["observe_only"].as_bool().ok_or(INVALID)?,
            };
            item.validate(&[]).map_err(|_| INVALID)?;
            if Self::duplicate(&items, &item, None) {
                return Err(INVALID);
            }
            items.push(item);
        }
        Ok(items)
    }

    fn duplicate(items: &[Template], item: &Template, skip: Option<usize>) -> bool {
        let title = item.title.to_lowercase();
        items.iter().enumerate().any(|(i, other)| {
            Some(i) != skip && (other.title.to_lowercase() == title || other.text == item.text)
        })
    }

    pub(super) fn save(
        &mut self,
        at: Option<usize>,
        item: &Template,
        keys: &[&str],
    ) -> Result<(), &'static str> {
        if self.blocked {
            return Err(INVALID);
        }
        let mut item = item.clone();
        item.title = item.title.trim().into();
        item.validate(keys)?;
        if Self::duplicate(&self.items, &item, at) {
            return Err("Такое название или текст уже есть в «Избранном».");
        }
        let mut candidate = self.items.clone();
        match at {
            Some(i) => *candidate.get_mut(i).ok_or(CHANGED)? = item,
            None if self.full() => {
                return Err("Сохранено 24 шаблона. Удалите один, чтобы добавить новый.")
            }
            None => candidate.insert(0, item),
        }
        self.commit(candidate)
    }

    pub(super) fn remove(&mut self, i: usize) -> Result<(), &'static str> {
        if self.blocked || i >= self.items.len() {
            return Err(INVALID);
        }
        let mut candidate = self.items.clone();
        candidate.remove(i);
        self.commit(candidate)
    }

    fn commit(&mut self, candidate: Vec<Template>) -> Result<(), &'static str> {
        if let Some(path) = self.path.as_deref() {
            // Do not resurrect externally deleted entries or overwrite a damaged file.
            if Self::read(path)? != self.items {
                return Err(CHANGED);
            }
            let templates = candidate
                .iter()
                .map(|t| json!({"title": t.title, "text": t.text, "observe_only": t.observe_only}))
                .collect::<Vec<_>>();
            let bytes = serde_json::to_vec_pretty(&json!({"version":1,"templates":templates}))
                .map_err(|_| IO)?;
            if bytes.len() as u64 > MAX_FILE {
                return Err(IO);
            }
            write_config(path, &bytes).map_err(|_| IO)?;
        } else if !cfg!(test) {
            return Err(IO);
        }
        self.items = candidate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_explicit_user_text_survives_a_restart_and_delete() {
        let root =
            std::env::temp_dir().join(format!("skyfade-favorites-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join(FILE);
        let mut b = Book::from_path(path.clone());
        let mut item = Template::for_prompt("  Сверь цену\nи дату, ничего не нажимая.".into());
        assert!(!path.exists());
        b.save(None, &item, &[]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        }
        let v: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            v,
            json!({"version":1,"templates":[{"title":item.title,"text":item.text,"observe_only":true}]})
        );
        let mut restarted = Book::from_path(path.clone());
        assert!(restarted.items() == [item.clone()]);
        item.title = "Цены".into();
        item.observe_only = false;
        restarted.save(Some(0), &item, &[]).unwrap();
        assert_eq!(b.remove(0), Err(CHANGED));
        assert_eq!(b.items().len(), 1);
        assert!(Book::from_path(path.clone()).items() == [item]);
        restarted.remove(0).unwrap();
        assert!(Book::from_path(path.clone()).items().is_empty());
        assert!(!fs::read_to_string(&path).unwrap().contains("Сверь цену"));
        for malformed in [
            b"invalid-json".to_vec(),
            br#"{"version":2,"templates":[]}"#.to_vec(),
            br#"{"version":1,"templates":[],"secret":"dummy"}"#.to_vec(),
            br#"{"version":1,"templates":[{"title":"Task","text":"demo","nav":true}]}"#.to_vec(),
            br#"{"version":1,"templates":[{"title":"Test","text":"demo","observe_only":"true"}]}"#.to_vec(),
            br#"{"version":1,"templates":[{"title":"Test","text":"demo"}]}"#.to_vec(),
            br#"{"version":1,"templates":[{"title":"Test","text":"demo","observe_only":true,"nav":true}]}"#.to_vec(),
            vec![0; MAX_FILE as usize + 1],
        ] {
            fs::write(&path, &malformed).unwrap();
            let mut broken = Book::from_path(path.clone());
            assert!(broken.error().is_some());
            assert_eq!(
                broken.save(None, &Template::for_prompt("try".into()), &[]),
                Err(INVALID)
            );
            assert_eq!(fs::read(&path).unwrap(), malformed);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn keys_and_hidden_commands_cannot_be_saved_as_titles_or_text() {
        let mut b = Book::default();
        let hidden = "synthetic_fixture".repeat(7);
        assert!(matches!(
            Template::from_draft(&format!("Проверь {hidden}"), &[&hidden]),
            Err(SECRET)
        ));
        assert!(Template::from_draft("Привет", &[]).unwrap().observe_only);
        for bad in [
            "sk-not-a-real-test",
            "Authorization: Bearer synthetic",
            "api_key = secret",
            "Пароль: Пример",
            "API-ключ: тест",
            r#"{"token": "sample"}"#,
            "glpat-test-only",
            "eyj0lc3qXYza.sampleABCD.test-only",
            "ghp_FAKEonly123",
            "test-token-current",
            "test-token-draft",
            "a\u{202e}b",
            " ",
        ] {
            for item in [
                Template {
                    title: bad.into(),
                    text: "example".into(),
                    ..Template::default()
                },
                Template {
                    title: "example".into(),
                    text: bad.into(),
                    ..Template::default()
                },
            ] {
                assert!(b
                    .save(None, &item, &["test-token-current", "test-token-draft"])
                    .is_err());
                assert!(b.items().is_empty());
            }
        }
        assert!(b
            .save(None, &Template::for_prompt("Я".repeat(701)), &[])
            .is_err());
        let item = Template::for_prompt("Опиши, где находится кнопка ввода API-ключа.".into());
        assert!(b.save(None, &item, &["", ""]).is_ok());
    }

    #[test]
    fn bounded_edited_duplicate_and_search_behaviour() {
        let mut b = Book::default();
        for i in 0..MAX_TEMPLATES {
            let t = Template::for_prompt(format!("Ёлка {i} {}", "🟦".repeat(680)));
            assert!(t.title.chars().count() <= TITLE_LIMIT);
            b.save(None, &t, &[]).unwrap();
            assert!(b.save(None, &t, &[]).is_err());
        }
        assert!(b.full());
        assert!(b.items()[0].matches("23 елка"));
        assert!(!b.items()[0].matches("24 Ёлка"));
        assert!(b
            .save(None, &Template::for_prompt("extra".into()), &[])
            .is_err());
        b.save(Some(0), &Template::for_prompt("edited".into()), &[])
            .unwrap();
        b.remove(0).unwrap();
        assert!(!b.full());
        assert!(b.remove(usize::MAX).is_err());
        assert!(b
            .save(
                Some(usize::MAX),
                &Template::for_prompt("edited".into()),
                &[]
            )
            .is_err());
    }
}
