//! Minimal, short-lived bindings for the pinned Vosk C API. A model and its
//! decoder belong to a single recording: no resident model or audio history.
use super::{active, pack::Pack, AtomicBool, NO_SPEECH, SAMPLE_RATE};
use libloading::{Library, Symbol};
use std::{
    ffi::{c_char, c_float, c_int, c_void, CStr},
    path::Path,
    ptr::NonNull,
};

const ENGINE_ERR: &str = "Не удалось открыть локальный движок речи. Проверьте голосовой пакет.";
const DECODE_ERR: &str = "Не удалось распознать речь. Повторите команду или введите её вручную.";
const TOO_LONG: &str = "Слишком длинная фраза. Скажите одну короткую команду.";
const MAX_CHARS: usize = 300; // Room for a 256-character payload and its verb.

type Handle = *mut c_void;
type LogLevel = unsafe extern "C" fn(c_int);
type NewModel = unsafe extern "C" fn(*const c_char) -> Handle;
type NewRecognizer = unsafe extern "C" fn(Handle, c_float) -> Handle;
type Accept = unsafe extern "C" fn(Handle, *const i16, c_int) -> c_int;
type GetResult = unsafe extern "C" fn(Handle) -> *const c_char;
type Free = unsafe extern "C" fn(Handle);

struct Owned<'lib>(NonNull<c_void>, Symbol<'lib, Free>);
impl Drop for Owned<'_> {
    fn drop(&mut self) {
        // SAFETY: sole owner and matching destructor; the Symbol ties
        // this handle's lifetime to the live Vosk library.
        unsafe { (self.1)(self.0.as_ptr()) };
    }
}

fn load(path: &Path) -> Result<Library, String> {
    if !path.is_absolute() {
        return Err(ENGINE_ERR.into());
    }
    #[cfg(windows)]
    {
        use libloading::os::windows::Library as WinLibrary;
        const DLL_LOAD_DIR: u32 = 0x100;
        const SYSTEM32: u32 = 0x800;
        // SAFETY: absolute path inside the verified pack. Restrict its
        // imports to that directory and Windows' system DLL directory.
        unsafe { WinLibrary::load_with_flags(path, DLL_LOAD_DIR | SYSTEM32) }
            .map(Library::from)
            .map_err(|_| ENGINE_ERR.to_string())
    }
    #[cfg(unix)]
    {
        // SAFETY: absolute path inside the verified pack, never a search name.
        unsafe { Library::new(path) }.map_err(|_| ENGINE_ERR.to_string())
    }
}

pub(super) fn decode(pack: &Pack, samples: &[i16], cancel: &AtomicBool) -> Result<String, String> {
    active(cancel)?;
    let path = pack.model_path()?;
    let lib = load(&pack.library())?;
    // SAFETY: fixed signatures from vosk_api.h for the verified release.
    // Symbols never outlive lib. Resolve every destructor before allocation.
    let (set_log, create_model, free_model, create_rec, free_rec, accept, result, finish) = unsafe {
        (
            lib.get::<LogLevel>(b"vosk_set_log_level\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<NewModel>(b"vosk_model_new\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<Free>(b"vosk_model_free\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<NewRecognizer>(b"vosk_recognizer_new\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<Free>(b"vosk_recognizer_free\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<Accept>(b"vosk_recognizer_accept_waveform_s\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<GetResult>(b"vosk_recognizer_result\0")
                .map_err(|_| ENGINE_ERR)?,
            lib.get::<GetResult>(b"vosk_recognizer_final_result\0")
                .map_err(|_| ENGINE_ERR)?,
        )
    };
    active(cancel)?;
    // SAFETY: jobs are serialized. path is NUL-terminated and lives longer
    // than the model. The model outlives the recognizer on every return path.
    unsafe { set_log(-1) };
    let model = Owned(
        NonNull::new(unsafe { create_model(path.as_ptr()) }).ok_or(ENGINE_ERR)?,
        free_model,
    );
    active(cancel)?;
    // SAFETY: live model and the sample rate used to capture this buffer.
    let rec = Owned(
        NonNull::new(unsafe { create_rec(model.0.as_ptr(), SAMPLE_RATE as f32) })
            .ok_or(ENGINE_ERR)?,
        free_rec,
    );
    let r = rec.0.as_ptr();
    let mut text = String::new();
    for chunk in samples.chunks(SAMPLE_RATE / 8) {
        active(cancel)?;
        // SAFETY: accept_waveform_s takes the number of short *samples*,
        // not bytes, and does not retain the pointer.
        match unsafe { accept(r, chunk.as_ptr(), chunk.len() as c_int) } {
            0 => {}
            // SAFETY: copy the borrowed result before the next API call.
            1 => unsafe { copy_result(&mut text, result(r))? },
            _ => return Err(DECODE_ERR.into()),
        }
    }
    active(cancel)?;
    // SAFETY: collect the final segment while its recognizer is alive.
    unsafe { copy_result(&mut text, finish(r))? };
    if text.is_empty() {
        return Err(NO_SPEECH.into());
    }
    Ok(text)
}

/// # Safety
/// ptr is null or a NUL-terminated result owned by a live, unmodified Vosk
/// recognizer. The returned string does not borrow from the recognizer.
unsafe fn copy_result(out: &mut String, ptr: *const c_char) -> Result<(), String> {
    if ptr.is_null() {
        return Err(DECODE_ERR.into());
    }
    // SAFETY: caller provides the current recognizer result, used immediately.
    append_result(out, unsafe { CStr::from_ptr(ptr) }.to_bytes())
}

fn append_result(out: &mut String, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > 4096 {
        return Err(TOO_LONG.into());
    }
    let json: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| DECODE_ERR)?;
    let text = json
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or(DECODE_ERR)?;
    if !text.chars().all(crate::core::is_reviewable) {
        return Err(DECODE_ERR.into());
    }
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    if out.chars().count() + text.chars().count() + usize::from(!out.is_empty()) > MAX_CHARS {
        return Err(TOO_LONG.into());
    }
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(text);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_earlier_speech_when_an_utterance_has_a_pause() {
        let mut text = String::new();
        for phrase in ["", "напиши ", " доброе утро", ""] {
            append_result(
                &mut text,
                serde_json::json!({"text":phrase}).to_string().as_bytes(),
            )
            .unwrap();
        }
        assert_eq!(text, "напиши доброе утро");
    }

    #[test]
    fn invalid_or_misleading_transcript_is_not_returned() {
        for bytes in [
            b"no".as_slice(),
            br#"{"partial":"click"}"#,
            br#"{"text":123}"#,
            br#"{"text":"click\n"}"#,
            br#"{"text":"ab\u202ecd"}"#,
            br#"{"text":"ab\u0000cd"}"#,
        ] {
            assert!(append_result(&mut String::new(), bytes).is_err());
        }
        let mut text = "a".repeat(MAX_CHARS - 1);
        assert!(append_result(&mut text, br#"{"text":"b"}"#).is_err());
    }
}
