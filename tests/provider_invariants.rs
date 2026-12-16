#![allow(dead_code)]

#[path = "../src/chat.rs"]
mod chat;
#[path = "../src/core.rs"]
mod core;
#[path = "../src/providers.rs"]
mod providers;
#[path = "../src/types.rs"]
mod types;
#[path = "../src/vision.rs"]
mod vision;

use providers::{validate_base, validate_model, Kind};
use url::Url;

fn random(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state as usize
}

#[test]
fn generated_profiles_cannot_normalize_into_an_ambiguous_network_request() {
    let seeds = [
        "https://api.skyfade.example/v1",
        "https://api.openai.com/v1",
        "https://openrouter.ai/api/v1",
        "https://generativelanguage.googleapis.com/v1beta/openai",
    ];
    let symbols = [
        "a", "1", "-", ".", "/", "?", "#", "@", "%", " ", "\\", ":", "\n", "💠", "\0",
    ];
    let mut random_state = 0xe820c8a772e208fa;
    let mut accepted = 0;
    for _ in 0..45_000 {
        let v = random(&mut random_state);
        let seed = seeds[v % seeds.len()];
        let mut candidate = seed.to_owned();
        if !v.is_multiple_of(7) {
            for _ in 0..(1 + v % 4) {
                let characters: Vec<usize> = candidate
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain([candidate.len()])
                    .collect();
                let i = random(&mut random_state) % characters.len();
                candidate.insert_str(
                    characters[i],
                    symbols[random(&mut random_state) % symbols.len()],
                );
            }
        }
        let kind = Kind::ALL[random(&mut random_state) % Kind::ALL.len()];
        if let Ok(url) = validate_base(kind, &candidate) {
            accepted += 1;
            assert_eq!(url, candidate.strip_suffix('/').unwrap_or(&candidate));
            let parsed = Url::parse(&url).unwrap();
            assert_eq!(parsed.scheme(), "https");
            assert!(parsed.domain().is_some() && parsed.port().is_none());
            assert!(parsed.username().is_empty() && parsed.password().is_none());
            assert!(parsed.query().is_none() && parsed.fragment().is_none());
            assert!(!url.contains(['%', '@', '\\', '\n']));
            if kind != Kind::Custom {
                assert_eq!(url, kind.endpoint());
            }
        }
    }
    assert!(accepted > 500, "must test positive cases as well");
}

#[test]
fn model_ids_are_bounded_and_do_not_need_url_decoding() {
    let mut state = 0x5ca4495c8e8952bb;
    let symbols = ["z", "3", "/", "_", ":", "-", ".", "@", "%", " ", "\n", "🌱"];
    let mut accepted = 0;
    for i in 0usize..20_000 {
        let mut input = if i.is_multiple_of(3) {
            "test/generic-model".to_owned()
        } else {
            String::new()
        };
        for _ in 0..(random(&mut state) % 170) {
            let item = symbols[random(&mut state) % symbols.len()];
            input.push_str(item);
        }
        if validate_model(&input).is_ok() {
            accepted += 1;
            assert!(input.len() <= 160 && input.is_ascii());
            assert!(input
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b)));
            assert!(!input.contains("..") && !input.contains("//"));
        }
    }
    assert!(accepted > 15);
}
