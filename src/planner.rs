//! A small local command language: no network or access to the user's screen.
//!
//! The only input here is editable user text (possibly a reviewed local
//! transcript) and an optional point the user picked on a frozen frame.
//! Result values are proposals; this module has no OS dispatch capability.
use crate::{
    core::check_action,
    types::{Action, Target},
};

const HELP: &str = "Например: «нажми сюда», «нажми в центр», «нажми 120 80» или «введи Привет».";
const MAX_COMMAND_BYTES: usize = 1_280;

/// Recognizes exactly one action. Unknown words never imply a click; even
/// words resembling another command inside a dictation stay literal text.
pub fn parse(text: &str, target: &Target, selected: Option<(u32, u32)>) -> Result<Action, String> {
    if text.len() > MAX_COMMAND_BYTES {
        return Err("Слишком длинная команда. Сократи её до одного действия.".into());
    }
    // Reject even trailing Enter and Tab; the UI, not the parser, owns clicks
    // and keyboard shortcuts. Native dispatch will perform validation again.
    if !text.chars().all(crate::core::is_reviewable) {
        return Err("Нужна одна команда в одной строке.".into());
    }
    let mut source = text.trim();
    let (first, rest) = head(source);
    if matches!(
        first.as_str(),
        "пожалуйста" | "пожалуйста," | "please" | "please,"
    ) {
        source = rest;
    }
    let (verb, rest) = head(source);
    let action = match verb.as_str() {
        "введи"
        | "введите"
        | "напиши"
        | "напишите"
        | "напечатай"
        | "напечатайте"
        | "набери"
        | "наберите"
        | "type"
        | "write" => {
            if rest.is_empty() {
                return Err("После команды добавь текст, например «введи Привет».".into());
            }
            // Keep case and punctuation. Do not interpret escape sequences,
            // hotkeys, delimiters, command substitutions or quoted commands.
            Action::TypeText(rest.to_owned())
        }
        "нажми" | "нажмите" | "клик" | "кликни" | "кликните" | "щёлкни" | "щелкни" | "щёлкните"
        | "щелкните" | "click" => {
            let argument = rest.trim_end_matches(['.', '!']).trim();
            let lower = argument.to_lowercase();
            let words: Vec<_> = lower.split_whitespace().collect();
            let (x, y) = match words.as_slice() {
                []
                | ["сюда"]
                | ["здесь"]
                | ["here"]
                | ["туда"]
                | ["точка"]
                | ["на", "точку"]
                | ["по", "точке"]
                | ["на", "выбранную", "точку"]
                | ["в", "выбранной", "точке"]
                | ["selected", "point"]
                | ["the", "selected", "point"]
                | ["on", "selected", "point"] => {
                    selected.ok_or_else(|| "Сначала укажи точку на снимке окна.".to_owned())?
                }
                ["центр"]
                | ["в", "центр"]
                | ["в", "центре"]
                | ["по", "центру"]
                | ["в", "центр", "окна"]
                | ["в", "центре", "окна"]
                | ["по", "центру", "окна"]
                | ["center"]
                | ["centre"]
                | ["in", "the", "center"]
                | ["in", "the", "centre"] => (target.width / 2, target.height / 2),
                _ => coordinates(&lower, &words).ok_or_else(|| {
                    "Укажи X и Y целыми числами, например «нажми 120 80».".to_owned()
                })?,
            };
            Action::Click { x, y }
        }
        "стоп" | "отмена" | "stop" | "cancel" => {
            return Err("Останови действие кнопкой «Стоп». Голос не подтверждает действия.".into())
        }
        _ => return Err(HELP.into()),
    };
    check_action(target, &action)?;
    Ok(action)
}

/// Split on the first *actual* separator, before lowercasing the verb. This
/// keeps UTF-8 byte offsets independent of any Unicode case expansion.
fn head(text: &str) -> (String, &str) {
    match text.find(|c: char| c.is_whitespace() || c == ':') {
        Some(i) => {
            let rest = text[i..].strip_prefix(':').unwrap_or(&text[i..]);
            (text[..i].to_lowercase(), rest.trim_start())
        }
        None => (text.to_lowercase(), ""),
    }
}

fn decimal(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn coordinates(arg: &str, words: &[&str]) -> Option<(u32, u32)> {
    if let Some((x, y)) = arg.split_once(',') {
        return Some((decimal(x.trim())?, decimal(y.trim())?));
    }
    if let [x, y] = words {
        return Some((decimal(x)?, decimal(y)?));
    }
    // Voice recognizers commonly return number words rather than digits.
    // Require a separator: "сто двадцать на восемьдесят" is unambiguous,
    // "сто двадцать восемьдесят" is not. Never guess a missing coordinate.
    let p = words
        .iter()
        .position(|w| matches!(*w, "на" | "и" | "by" | "and"))?;
    Some((number(&words[..p])?, number(&words[p + 1..])?))
}

/// One decimal integer or a Russian cardinal. Spoken values are parsed
/// strictly, not by fuzzy matching. Bounds still belong to check_action.
fn number(words: &[&str]) -> Option<u32> {
    if let [word] = words {
        if let Some(n) = decimal(word) {
            return Some(n);
        }
        if *word == "ноль" || *word == "нуль" {
            return Some(0);
        }
    }
    let Some(i) = words
        .iter()
        .position(|w| matches!(*w, "тысяча" | "тысячу" | "тысячи" | "тысяч"))
    else {
        return cardinal(words, false);
    };
    // Both "тысяча двести" and "одну тысячу двести" are explicit.
    // A second scale, mixed words/digits or disagreement (e.g. "сто
    // тысячи", "две тысяч") is not interpreted as a coordinate.
    let prefix = &words[..i];
    let scale = words[i];
    let thousands = if prefix.is_empty() {
        if !matches!(scale, "тысяча" | "тысячу") {
            return None;
        }
        1
    } else {
        let n = cardinal(prefix, true)?;
        let agrees = match n % 10 {
            1 if n != 11 => matches!(
                (prefix.last().copied(), scale),
                (Some("одна"), "тысяча") | (Some("одну"), "тысячу")
            ),
            2..=4 if !(12..=14).contains(&n) => scale == "тысячи",
            _ => scale == "тысяч",
        };
        if n > 99 || !agrees {
            return None;
        }
        n
    };
    let suffix = &words[i + 1..];
    let rest = if suffix.is_empty() {
        0
    } else {
        cardinal(suffix, false)?
    };
    Some(thousands * 1_000 + rest)
}

/// One group from 1 to 999. A descending scale rejects "сто сто" and
/// "двадцать десять". Only the group before a thousand uses feminine units.
fn cardinal(words: &[&str], feminine: bool) -> Option<u32> {
    if words.is_empty() || words.len() > 3 {
        return None;
    }
    const ONES: [&str; 19] = [
        "один",
        "два",
        "три",
        "четыре",
        "пять",
        "шесть",
        "семь",
        "восемь",
        "девять",
        "десять",
        "одиннадцать",
        "двенадцать",
        "тринадцать",
        "четырнадцать",
        "пятнадцать",
        "шестнадцать",
        "семнадцать",
        "восемнадцать",
        "девятнадцать",
    ];
    const TENS: [&str; 8] = [
        "двадцать",
        "тридцать",
        "сорок",
        "пятьдесят",
        "шестьдесят",
        "семьдесят",
        "восемьдесят",
        "девяносто",
    ];
    const HUNDREDS: [&str; 9] = [
        "сто",
        "двести",
        "триста",
        "четыреста",
        "пятьсот",
        "шестьсот",
        "семьсот",
        "восемьсот",
        "девятьсот",
    ];
    let mut limit = 1000;
    let mut result = 0;
    for w in words {
        let n = if feminine && matches!(*w, "одна" | "одну") {
            1
        } else if feminine && *w == "две" {
            2
        } else if feminine && matches!(*w, "один" | "два") {
            return None;
        } else if let Some(i) = HUNDREDS.iter().position(|s| s == w) {
            100 * (1 + i as u32)
        } else if let Some(i) = TENS.iter().position(|s| s == w) {
            10 * (2 + i as u32)
        } else {
            1 + ONES.iter().position(|s| s == w)? as u32
        };
        if n >= limit {
            return None;
        }
        result += n;
        limit = if n >= 100 {
            100
        } else if n >= 20 {
            10
        } else {
            1
        };
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> Target {
        Target {
            id: 21,
            pid: 370,
            generation: 1,
            title: "Test".into(),
            width: 1001,
            height: 1000,
        }
    }

    #[test]
    fn point_must_be_named_or_explicitly_selected() {
        for s in [
            "Нажми сюда",
            "нажмите здесь",
            "click here",
            "click",
            "please, click selected point",
            "Щёлкни по точке.",
        ] {
            assert!(parse(s, &target(), None).is_err(), "{s}");
            assert_eq!(
                parse(s, &target(), Some((8, 77))),
                Ok(Action::Click { x: 8, y: 77 }),
                "{s}"
            );
            assert!(parse(s, &target(), Some((1001, 0))).is_err(), "{s}");
        }
        for s in [
            "пожалуйста, нажми в центр",
            "CLICK CENTRE!",
            "нажми в центре окна",
            "кликни по центру",
        ] {
            assert_eq!(
                parse(s, &target(), Some((8, 77))),
                Ok(Action::Click { x: 500, y: 500 }),
                "{s}"
            );
        }
    }

    #[test]
    fn deliberate_coordinates_only() {
        for s in [
            "нажми 120 80",
            "click:120,80",
            "Нажми 120, 80.",
            "клик сто двадцать на восемьдесят",
            "click 120 by 80",
        ] {
            assert_eq!(
                parse(s, &target(), None),
                Ok(Action::Click { x: 120, y: 80 }),
                "{s}"
            );
        }
        assert_eq!(
            parse("нажми ноль и девятьсот девяносто девять", &target(), None),
            Ok(Action::Click { x: 0, y: 999 })
        );
        assert_eq!(
            parse("click 1000 999", &target(), None),
            Ok(Action::Click { x: 1000, y: 999 })
        );
        for s in [
            "click -0 1",
            "click +1 5",
            "click 4.5 10",
            "click 1,2,3",
            "click 1 2 then 3 4",
            "click 1001 20",
            "click 0 1000",
            "нажми сто сто на один",
            "клик тринадцать один и два",
            "click 429496729600 0",
            "click 1 2\n",
            "нажми ноль один и два",
            "click 0x10 8",
        ] {
            assert!(parse(s, &target(), Some((8, 77))).is_err(), "{s}");
        }
    }

    #[test]
    fn spoken_coordinates_respect_real_desktop_edges() {
        let hd = Target {
            width: 1920,
            height: 1080,
            ..target()
        };
        let uhd = Target {
            width: 3840,
            height: 2160,
            ..target()
        };
        for (request, t, x, y) in [
            ("нажми тысяча двести на семьсот", &hd, 1200, 700),
            ("нажмите одну тысячу и одну тысячу", &hd, 1000, 1000),
            (
                "нажми тысяча девятьсот девятнадцать на тысячу семьдесят девять",
                &hd,
                1919,
                1079,
            ),
            (
                "нажми три тысячи восемьсот тридцать девять на две тысячи сто пятьдесят девять",
                &uhd,
                3839,
                2159,
            ),
            ("нажми две тысячи двадцать и 1024", &uhd, 2020, 1024),
        ] {
            assert_eq!(
                parse(request, t, Some((4, 5))),
                Ok(Action::Click { x, y }),
                "{request}"
            );
        }
        for request in [
            "нажми тысяча девятьсот двадцать на ноль",
            "нажми ноль на тысячу восемьдесят",
            "нажми две тысячи на 0",
            "нажми тысяча двести семьсот",
        ] {
            assert!(parse(request, &hd, Some((4, 5))).is_err(), "{request}");
        }
    }

    #[test]
    fn thousands_have_one_scale_and_agree_with_the_quantity() {
        for (prefix, thousands) in [
            ("тысяча", 1),
            ("одна тысяча", 1),
            ("одну тысячу", 1),
            ("две тысячи", 2),
            ("четыре тысячи", 4),
            ("пять тысяч", 5),
            ("десять тысяч", 10),
            ("одиннадцать тысяч", 11),
            ("двенадцать тысяч", 12),
            ("четырнадцать тысяч", 14),
            ("двадцать тысяч", 20),
            ("двадцать одна тысяча", 21),
            ("двадцать одну тысячу", 21),
            ("двадцать две тысячи", 22),
            ("тридцать две тысячи", 32),
            ("девяносто девять тысяч", 99),
        ] {
            for (tail, units) in [
                ("", 0),
                ("один", 1),
                ("два", 2),
                ("десять", 10),
                ("сто четыре", 104),
                ("девятьсот девяносто девять", 999),
            ] {
                let phrase = format!("{prefix} {tail}");
                let words: Vec<_> = phrase.split_whitespace().collect();
                assert_eq!(number(&words), Some(thousands * 1000 + units), "{phrase}");
            }
        }
        for bad in [
            "тысячи",
            "тысяч",
            "две",
            "одну",
            "две тысяч",
            "две тысяча",
            "два тысячи",
            "один тысяча",
            "одна тысячу",
            "одну тысяча",
            "тысяча ноль",
            "тысяча три тысячи",
            "11 тысяч",
            "тысяча 10",
            "десять одна тысяча",
            "одиннадцать тысяча",
            "двенадцать тысячи",
            "двадцать две тысяч",
            "четыре тысяч",
            "сто тысяч",
            "тысяча сорок пять шесть",
            "минус тысяча",
            "тысяча и сто",
        ] {
            let words: Vec<_> = bad.split_whitespace().collect();
            assert_eq!(number(&words), None, "{bad}");
        }
    }

    #[test]
    fn dictation_is_only_a_literal() {
        for (request, literal) in [
            ("ВВЕДИ: ПрИвЕт, Я!", "ПрИвЕт, Я!"),
            ("Напишите доброе утро", "доброе утро"),
            ("Напиши «Привет» и нажми здесь", "«Привет» и нажми здесь"),
            ("type A  B→C", "A  B→C"),
            ("type C:\\Users\\Name", "C:\\Users\\Name"),
            ("type :colon", ":colon"),
        ] {
            assert_eq!(
                parse(request, &target(), None),
                Ok(Action::TypeText(literal.into()))
            );
        }
        assert!(parse(&format!("введи {}", "ж".repeat(256)), &target(), None).is_ok());
        assert!(parse(&format!("введи {}", "ж".repeat(257)), &target(), None).is_err());
    }

    #[test]
    fn no_action_from_unknown_ambiguous_or_invisible_input() {
        for s in [
            "",
            "напиши",
            "type\tsecret",
            "type a\0b",
            "type a\u{202e}b",
            "type a\u{200b}b",
            "нажми сюда и потом туда",
            "не нажми сюда",
            "центр",
            "помощь",
            "нажми дважды",
            "нажми в центр?",
            "отмена",
            "стоп",
            "click here; click here",
            "click 0,0\nclick 1,1",
            "send keys enter",
            "please, please click",
            "clicking",
        ] {
            assert!(parse(s, &target(), Some((5, 6))).is_err(), "{s}");
        }
    }
}
