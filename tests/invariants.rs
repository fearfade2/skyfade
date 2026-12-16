#![allow(dead_code)]

#[path = "../src/core.rs"]
mod core;
#[path = "../src/planner.rs"]
mod planner;
#[path = "../src/types.rs"]
mod types;

use crate::core::{check_action, Session};
use crate::types::{Action, Frame, Target};

fn target() -> Target {
    Target {
        id: 21,
        pid: 137,
        generation: 79865,
        title: "Тест — Окно".into(),
        width: 23,
        height: 17,
    }
}

fn rand(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state as usize
}

#[test]
fn malformed_unicode_never_panics_and_success_is_one_validated_action() {
    let target = target();
    let mut random = 0x8109a470b42eed43;
    let alphabet = [
        ' ', ',', '.', '\u{200b}', '\u{202e}', '\n', '\t', '\0', 'a', '9', 'т', 'ё', '😀', '1',
        '2', '-', ':',
    ];
    let verbs = [
        "",
        "напечатай ",
        "click ",
        "введи:",
        "нанеси ",
        "нажми ",
        "напиши ",
        "please, type ",
    ];
    let mut good = 0;
    for _ in 0..28_000 {
        let p = rand(&mut random) % verbs.len();
        let n = rand(&mut random) % 96;
        let mut text = verbs[p].to_owned();
        for _ in 0..n {
            text.push(alphabet[rand(&mut random) % alphabet.len()]);
        }
        let point = (rand(&mut random) as u32 % 31, rand(&mut random) as u32 % 27);
        if let Ok(a) = planner::parse(&text, &target, Some(point)) {
            good += 1;
            assert!(check_action(&target, &a).is_ok());
            if let Action::Click { x, y } = a {
                assert!(x < target.width && y < target.height);
            }
        }
    }
    assert!(good > 100);
}

#[test]
fn every_mutated_native_window_identity_is_refused_once() {
    let base = target();
    let mut rng = 0xfbb298ad678a48f1;
    let frame = Frame {
        width: base.width,
        height: base.height,
        rgba: vec![0; (base.width * base.height * 4) as usize],
    };
    let mut session = Session::new();
    for _ in 0..3000 {
        let mut mutated = base.clone();
        let v = 1 + (rand(&mut rng) % 40) as u32;
        match rand(&mut rng) % 6 {
            0 => mutated.id += v as u64,
            1 => mutated.pid += v,
            2 => mutated.generation += v as u64,
            3 => mutated.width += v,
            4 => mutated.height += v,
            _ => mutated.title.push_str(" · другое окно"),
        }
        let id = session
            .propose(&base, &frame, Action::Click { x: 2, y: 5 })
            .unwrap();
        assert!(session.confirm(id, &mutated).is_err());
        assert!(session.confirm(id, &base).is_err());
    }
}
