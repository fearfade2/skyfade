//! Optional Russian dictation. Nothing here can click, type, or authorize an
//! action. The native UI explicitly requests one recording on a worker; the
//! only successful result is editable text. No process, network or audio file.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as input;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as input;

mod pack;
mod vosk;

const SAMPLE_RATE: usize = 16_000;
const LIMIT_SECONDS: usize = 6;
const MAX_SAMPLES: usize = SAMPLE_RATE * LIMIT_SECONDS;
const NO_SPEECH: &str = "Не расслышал речь. Проверьте микрофон или напишите команду.";
const CANCELLED: &str = "Запись отменена.";
const BUSY: &str = "Микрофон уже занят. Подождите окончания предыдущей записи.";
static RECORDING: Mutex<()> = Mutex::new(());
static DECODING: AtomicBool = AtomicBool::new(false);

/// Short label for an active voice job, including the interval after the
/// device closes but before inference has produced an editable transcript.
pub fn progress() -> &'static str {
    if DECODING.load(Ordering::Acquire) {
        "Распознаю…"
    } else {
        "Слушаю…"
    }
}

struct Decoding;
impl Drop for Decoding {
    fn drop(&mut self) {
        DECODING.store(false, Ordering::Release);
    }
}

/// Checks just the local layout. No library initialization, hardware probe,
/// active microphone or model allocation on startup.
pub fn status() -> Result<String, String> {
    ready_pack()?;
    Ok("Русский · локально · до 6 с".into())
}

fn ready_pack() -> Result<pack::Pack, String> {
    let pack = pack::Pack::locate()?;
    // In particular, do not request audio on Windows if the pinned decoder
    // cannot address this location without losing part of its path.
    pack.model_path()?;
    Ok(pack)
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

/// A short capture may not continue after a long system suspend. On Linux
/// Instant can pause during sleep; use the wall clock only as a second cap.
struct CaptureWindow(Instant, SystemTime);
impl CaptureWindow {
    fn start() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    fn open(&self) -> Result<bool, String> {
        Self::within(self.0.elapsed(), self.1.elapsed().ok())
    }

    fn within(elapsed: Duration, wall: Option<Duration>) -> Result<bool, String> {
        let cap = Duration::from_secs(LIMIT_SECONDS as u64);
        match wall {
            Some(wall) if wall.abs_diff(elapsed) <= Duration::from_millis(500) => {
                Ok(wall < cap && elapsed < cap)
            }
            _ => Err("Запись прервана после изменения времени. Повторите команду.".into()),
        }
    }
}

/// The cancellation flag belongs to exactly one job. Discard its transcript
/// even if cancellation arrives after capture (e.g. while loading the model).
pub fn listen(cancel: &AtomicBool) -> Result<String, String> {
    active(cancel)?;
    let _job = RECORDING.try_lock().map_err(|_| BUSY)?;
    let pack = ready_pack()?;
    active(cancel)?;
    // Capture promptly; a cold model load before recording would clip the
    // first words. The device is closed before the first byte is decoded.
    let samples = input::record(cancel)?;
    active(cancel)?;
    if !audible(&samples) {
        return Err(NO_SPEECH.into());
    }
    DECODING.store(true, Ordering::Release);
    let _decoding = Decoding;
    // Only the pinned native library and model may touch the audio. Verify
    // directly before load, not before a six-second recording interval.
    pack.verify(cancel)?;
    let transcript = vosk::decode(&pack, &samples, cancel);
    drop(samples);
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // A single short decoding burst can leave >150 MiB in glibc's
        // thread arenas after the model is freed. Give those pages back
        // on this worker, including on decode or cancellation errors.
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: glibc's thread-safe allocator hint takes no pointers;
        // it touches only free pages. Other C runtimes omit this step.
        unsafe { malloc_trim(0) };
    }
    active(cancel)?;
    transcript
}

/// Skip loading the recognizer on a muted device or an isolated click.
/// Count a few milliseconds over -48 dBFS, without clipping quiet syllables.
fn audible(samples: &[i16]) -> bool {
    samples.len() <= MAX_SAMPLES
        && samples.len() >= SAMPLE_RATE / 8
        && samples
            .iter()
            .filter(|x| x.unsigned_abs() >= 128)
            .nth(79)
            .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_budget_expires_and_cannot_be_extended_by_sleep_or_clock_rollback() {
        let one = Duration::from_secs(1);
        let limit = Duration::from_secs(LIMIT_SECONDS as u64);
        assert!(CaptureWindow::within(one, Some(one)).unwrap());
        assert!(!CaptureWindow::within(limit, Some(limit)).unwrap());
        assert!(!CaptureWindow::within(limit, Some(limit - Duration::from_millis(50))).unwrap());
        assert!(CaptureWindow::within(one, Some(limit + one)).is_err());
        assert!(CaptureWindow::within(one, None).is_err());
    }

    #[test]
    fn pre_cancelled_request_never_opens_device_or_needs_a_pack() {
        assert_eq!(listen(&AtomicBool::new(true)).unwrap_err(), CANCELLED);
    }

    #[test]
    fn busy_does_not_queue_another_microphone_session() {
        let _held = RECORDING.lock().unwrap();
        assert_eq!(listen(&AtomicBool::new(false)).unwrap_err(), BUSY);
    }

    #[test]
    fn no_inference_on_silence_click_or_invalid_buffer() {
        let mut audio = vec![0; MAX_SAMPLES];
        assert!(!audible(&audio));
        audio[30] = i16::MIN;
        assert!(!audible(&audio));
        audio[..80].fill(i16::MIN);
        assert!(audible(&audio));
        assert!(!audible(&audio[..200]));
        audio.push(i16::MAX);
        assert!(!audible(&audio));
    }
}
