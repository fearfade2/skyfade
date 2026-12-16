//! Session-only chat. No disk, network, automatic context collection, actions,
//! screenshots, or executable instructions. Only the UI can append a turn.
//! A visible message is *not* necessarily eligible for model context.
use crate::core::is_reviewable;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_THREADS: usize = 16;
const MAX_MESSAGES: usize = 128;
const MAX_LOCAL: usize = 4096;
pub const MAX_QUESTION: usize = 1024;
pub const MAX_ANSWER: usize = 2048;
pub const MAX_PAIRS: usize = 4;
pub const MAX_CONTEXT: usize = 4096;
const EMPTY_TITLE: &str = "Новый чат";

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum Role {
    User,
    Assistant,
    System,
}

pub struct Message {
    pub role: Role,
    pub text: String,
    dialogue: bool,
}

pub struct Thread {
    pub id: u64,
    pub title: String,
    pub messages: Vec<Message>,
}

impl Thread {
    fn blank() -> Self {
        // IDs correlate local UI events. A fresh chat should not receive a
        // reply from a deleted thread, even if the whole UI was reset.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            title: EMPTY_TITLE.into(),
            messages: Vec::new(),
        }
    }
}

/// Validate rather than silently editing a message. Keep whitespace, case,
/// punctuation and line breaks verbatim, including leading code indentation.
pub(crate) fn checked_len(text: &str, max: usize) -> Result<usize, String> {
    let count = text.chars().take(max + 1).count();
    if count > max {
        return Err(format!("В сообщении может быть до {max} символов."));
    }
    if text.trim().is_empty() {
        return Err("Напишите сообщение.".into());
    }
    if !text
        .chars()
        .all(|c| is_reviewable(c) || matches!(c, '\r' | '\n' | '\t'))
    {
        return Err("В сообщении есть скрытые управляющие символы.".into());
    }
    Ok(count)
}

fn title(text: &str) -> String {
    // Whitespace folding and ellipsis affect only the sidebar, never the body.
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = line.chars();
    let mut short: String = chars.by_ref().take(40).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

pub struct Chat {
    threads: Vec<Thread>,
    active: usize,
}

impl Default for Chat {
    fn default() -> Self {
        Self {
            threads: vec![Thread::blank()],
            active: 0,
        }
    }
}

impl Chat {
    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    pub fn active(&self) -> &Thread {
        &self.threads[self.active]
    }

    pub fn new_thread(&mut self) -> Result<u64, String> {
        // The sidebar only shows non-empty chats. Reuse an existing blank
        // one instead of letting repeated "New" clicks exhaust the limit.
        if let Some(index) = self.threads.iter().position(|t| t.messages.is_empty()) {
            self.active = index;
            return Ok(self.active().id);
        }
        if self.threads.len() >= MAX_THREADS {
            return Err(format!(
                "Открыто {MAX_THREADS} чатов. Удалите ненужный чат, чтобы начать новый."
            ));
        }
        self.threads.insert(0, Thread::blank());
        self.active = 0;
        Ok(self.active().id)
    }

    pub fn select(&mut self, id: u64) -> bool {
        let Some(index) = self.threads.iter().position(|t| t.id == id) else {
            return false;
        };
        self.active = index;
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let Some(index) = self.threads.iter().position(|t| t.id == id) else {
            return false;
        };
        self.threads.remove(index);
        if self.threads.is_empty() {
            self.clear();
        } else if self.active > index {
            self.active -= 1;
        } else if self.active == index {
            self.active = index.min(self.threads.len() - 1);
        }
        true
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Local-only messages, including action cards, errors and image advice.
    /// They cannot become context, even when their role is User or Assistant.
    pub fn push(&mut self, role: Role, text: impl Into<String>) -> Result<(), String> {
        self.append(role, text.into(), false)
    }

    /// Only explicit text questions and their successful plain-text replies.
    pub fn push_dialogue(&mut self, role: Role, text: impl Into<String>) -> Result<(), String> {
        self.append(role, text.into(), true)
    }

    fn append(&mut self, role: Role, text: String, dialogue: bool) -> Result<(), String> {
        let thread = &mut self.threads[self.active];
        let messages = &mut thread.messages;
        let limit = match (dialogue, role) {
            (false, _) => MAX_LOCAL,
            (true, Role::User) => MAX_QUESTION,
            (true, Role::Assistant)
                if messages
                    .last()
                    .is_some_and(|m| m.dialogue && m.role == Role::User) =>
            {
                MAX_ANSWER
            }
            _ => return Err("Нет текстового вопроса для этого ответа.".into()),
        };
        checked_len(&text, limit)?;
        // Reserve room for a reply. Never silently evict earlier messages.
        if messages.len() + 1 + usize::from(role == Role::User) > MAX_MESSAGES {
            return Err("Чат заполнен. Начните новый чат.".into());
        }
        if role == Role::User && !messages.iter().any(|m| m.role == Role::User) {
            thread.title = title(&text);
        }
        messages.push(Message {
            role,
            text,
            dialogue,
        });
        Ok(())
    }

    fn completed_turns(&self) -> impl Iterator<Item = (&str, &str)> {
        self.active().messages.windows(2).rev().filter_map(|pair| {
            let (q, a) = (&pair[0], &pair[1]);
            (q.dialogue && q.role == Role::User && a.dialogue && a.role == Role::Assistant)
                .then_some((q.text.as_str(), a.text.as_str()))
        })
    }

    /// The composer can decide whether to offer context without allocating,
    /// copying or counting transcript characters on every paint.
    pub fn has_context(&self) -> bool {
        self.completed_turns().next().is_some()
    }

    /// Return only completed text turns of this thread, oldest first. Call
    /// solely if the user has chosen to include prior text in the next query.
    pub fn context(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        let mut remaining = MAX_CONTEXT;
        for (q, a) in self.completed_turns().take(MAX_PAIRS) {
            let size = q.chars().count() + a.chars().count();
            if size > remaining {
                break;
            }
            remaining -= size;
            pairs.push((q.to_owned(), a.to_owned()));
        }
        pairs.reverse();
        pairs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Role::{Assistant, System, User};

    fn pair(chat: &mut Chat, q: &str, a: &str) {
        chat.push_dialogue(User, q).unwrap();
        chat.push_dialogue(Assistant, a).unwrap();
    }

    #[test]
    fn deleting_active_adjacent_and_final_threads_keeps_selection_valid() {
        let mut c = Chat::default();
        let first = c.active().id;
        c.push(System, "first").unwrap();
        let second = c.new_thread().unwrap();
        c.push(System, "second").unwrap();
        let third = c.new_thread().unwrap();
        assert!(c.select(second));
        assert!(c.remove(third));
        assert_eq!(c.active().id, second);
        assert!(c.remove(second));
        assert_eq!(c.active().id, first);
        assert!(!c.select(second));
        assert!(!c.remove(second));
        assert!(c.remove(first));
        assert_eq!(c.threads().len(), 1);
        assert_ne!(c.active().id, first);
        assert!(c.active().messages.is_empty());
    }

    #[test]
    fn new_reuses_an_empty_thread_and_context_detection_is_read_only() {
        let mut c = Chat::default();
        let original = c.active().id;
        for _ in 0..MAX_THREADS * 2 {
            assert_eq!(c.new_thread().unwrap(), original);
        }
        c.push(User, "локальный текст").unwrap();
        assert!(!c.has_context());
        pair(&mut c, "вопрос", "ответ");
        assert!(c.has_context());
        let draft = c.new_thread().unwrap();
        assert!(!c.has_context());
        assert!(c.select(original));
        assert!(c.has_context());
        assert_eq!(c.new_thread().unwrap(), draft);
        assert_eq!(c.threads().len(), 2);
    }

    #[test]
    fn clear_and_switch_never_mix_conversations() {
        let mut c = Chat::default();
        let old = c.active().id;
        pair(&mut c, "Один", "Первый");
        let later = c.new_thread().unwrap();
        assert!(c.context().is_empty());
        pair(&mut c, "Два", "Второй");
        assert_eq!(c.context(), [("Два".into(), "Второй".into())]);
        assert!(c.select(old));
        assert_eq!(c.context(), [("Один".into(), "Первый".into())]);
        c.clear();
        assert!(c.context().is_empty());
        assert!(!c.select(old));
        assert!(!c.select(later));
    }

    #[test]
    fn message_bytes_survive_long_sidebar_title_and_multiline_content() {
        let mut c = Chat::default();
        let original = format!("  Вопрос:\r\n\t{}  ", "☀".repeat(80));
        let answer = "    fn имя() {\n\tprintln!(\"世界\");\n}\n";
        pair(&mut c, &original, answer);
        let t = c.active();
        assert_eq!(t.messages[0].text, original);
        assert_eq!(t.messages[1].text, answer);
        assert_eq!(t.title.chars().count(), 41);
        assert!(t.title.starts_with("Вопрос: ☀"));
        assert!(t.title.ends_with('…'));
        assert_eq!(c.context(), [(original, answer.to_owned())]);
    }

    #[test]
    fn only_complete_explicit_text_turns_are_eligible() {
        let mut c = Chat::default();
        assert!(c.push_dialogue(System, "no").is_err());
        assert!(c.push_dialogue(Assistant, "orphan").is_err());
        c.push(User, "нажми сюда").unwrap();
        c.push(Assistant, "Показан снимок").unwrap();
        c.push_dialogue(User, "Неотвеченный вопрос").unwrap();
        c.push(System, "Отменено").unwrap();
        assert!(c.push_dialogue(Assistant, "late response").is_err());
        pair(&mut c, "Мой вопрос", "Мой ответ");
        c.push_dialogue(User, "Ещё не отправлено").unwrap();
        assert_eq!(c.context(), [("Мой вопрос".into(), "Мой ответ".into())]);
    }

    #[test]
    fn context_is_recent_chronological_and_bounded_by_unicode_scalars() {
        let mut c = Chat::default();
        for i in 0..7 {
            pair(&mut c, &i.to_string(), "да");
        }
        let pairs = c.context();
        assert_eq!(pairs.len(), 4);
        assert_eq!(pairs[0].0, "3");
        assert_eq!(pairs[3].0, "6");
        let q = "🦊".repeat(512);
        let a = "Я".repeat(1536);
        for _ in 0..2 {
            pair(&mut c, &q, &a);
        }
        assert_eq!(c.context().len(), 2);
        pair(&mut c, "y", "z");
        assert_eq!(c.context(), [(q, a), ("y".into(), "z".into())]);
    }

    #[test]
    fn invalid_and_oversize_content_never_appends_partial_message() {
        let mut c = Chat::default();
        for bad in ["", " \n ", "a\0b", "a\u{202e}b"] {
            assert!(c.push(User, bad).is_err());
        }
        assert!(c.push(System, "x".repeat(MAX_LOCAL + 1)).is_err());
        assert!(c.push_dialogue(User, "x".repeat(MAX_QUESTION + 1)).is_err());
        assert!(c.active().messages.is_empty());
        c.push_dialogue(User, "字".repeat(MAX_QUESTION)).unwrap();
        assert!(c
            .push_dialogue(Assistant, "X".repeat(MAX_ANSWER + 1))
            .is_err());
        c.push_dialogue(Assistant, "X".repeat(MAX_ANSWER)).unwrap();
        assert_eq!(c.active().messages.len(), 2);
    }

    #[test]
    fn capacity_limits_refuse_new_work_instead_of_losing_history() {
        let mut c = Chat::default();
        let original = c.active().id;
        for _ in 0..MAX_MESSAGES - 2 {
            c.push(System, "запись").unwrap();
        }
        c.push_dialogue(User, "последний вопрос").unwrap();
        assert!(c.push_dialogue(User, "без места для ответа").is_err());
        c.push_dialogue(Assistant, "последний ответ").unwrap();
        assert!(c.push(System, "лишняя").is_err());
        for _ in 1..MAX_THREADS {
            c.new_thread().unwrap();
            c.push(System, "ещё чат").unwrap();
        }
        assert!(c.new_thread().is_err());
        assert!(c.select(original));
        assert_eq!(c.active().messages.len(), MAX_MESSAGES);
        assert_eq!(c.active().messages[0].text, "запись");
    }
}
