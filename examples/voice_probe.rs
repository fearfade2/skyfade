//! Developer-only smoke probe. Deliberately excludes all device, UI, platform
//! and networking modules. The single input is a fixed synthetic PCM fixture.
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use types::{Action, Target};

#[allow(dead_code)]
#[path = "../src/core.rs"]
mod core;
#[path = "../src/voice/pack.rs"]
mod pack;
#[path = "../src/planner.rs"]
mod planner;
#[allow(dead_code)]
#[path = "../src/types.rs"]
mod types;
#[path = "../src/voice/vosk.rs"]
mod vosk;

// Interface expected by the production decoder and pack checker. This target
// must not import src/voice.rs, because that would also include mic backends.
const SAMPLE_RATE: usize = 16_000;
const NO_SPEECH: &str = "Synthetic speech not recognized";
const CANCELLED: &str = "Cancelled";
const PCM: &[u8; SAMPLE_RATE * 6 * 2] = include_bytes!("../qa/voice/dobroe-utro.s16le");
const PCM_SHA: &str = "170412dd26ef2e3411567dc80d0a65160d9cfe4624bd662350002db2bcf5aec9";

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

fn main() -> Result<(), String> {
    if format!("{:x}", Sha256::digest(PCM)) != PCM_SHA {
        return Err("Synthetic input checksum mismatch".into());
    }
    let samples: Vec<_> = PCM
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect();
    let cancel = AtomicBool::new(false);
    let voice = pack::Pack::locate()?;
    voice.verify(&cancel)?;
    println!("PASS voice pack integrity");
    let text = vosk::decode(&voice, &samples, &cancel)?;
    if text != "напиши доброе утро" {
        return Err(format!("Unexpected synthetic transcript: {text:?}"));
    }
    let target = Target {
        id: 1,
        pid: 1,
        generation: 1,
        title: "Synthetic only".into(),
        width: 640,
        height: 480,
    };
    if planner::parse(&text, &target, None)? != Action::TypeText("доброе утро".into()) {
        return Err("Unexpected command preview".into());
    }
    println!("PASS synthetic RU decode + literal preview (no microphone, no dispatch)");
    Ok(())
}
