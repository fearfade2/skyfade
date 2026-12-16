//! ALSA's default capture device. Nonblocking I/O limits cancellation latency
//! and avoids an external recorder, a child process or a temporary audio file.
use super::{active, AtomicBool, CaptureWindow, MAX_SAMPLES, SAMPLE_RATE};
use libloading::Library;
use std::{
    ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void},
    ptr, thread,
    time::Duration,
};

const DEVICE: &str = "Нет доступа к микрофону. Проверьте устройство записи ALSA по умолчанию.";
const FAILED: &str = "Запись прервалась. Проверьте микрофон и повторите.";
type Pcm = *mut c_void;
type Open = unsafe extern "C" fn(*mut Pcm, *const c_char, c_int, c_int) -> c_int;
type SetParams = unsafe extern "C" fn(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type Read = unsafe extern "C" fn(Pcm, *mut c_void, c_ulong) -> c_long;
type Close = unsafe extern "C" fn(Pcm) -> c_int;

struct Device(Pcm, Close);
impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: sole owner of a successfully opened capture handle. The
        // ALSA library outlives Device and the buffer is never queued.
        unsafe { (self.1)(self.0) };
    }
}

pub(super) fn record(cancel: &AtomicBool) -> Result<Vec<i16>, String> {
    active(cancel)?;
    // SAFETY: system libasound ABI (asoundlib.h); only these fixed symbols,
    // called with valid arguments while the library handle is live.
    let alsa = unsafe { Library::new("libasound.so.2") }
        .map_err(|_| "Для микрофона нужна системная библиотека libasound.so.2.")?;
    let (open, set, read, close) = unsafe {
        (
            alsa.get::<Open>(b"snd_pcm_open\0").map_err(|_| DEVICE)?,
            alsa.get::<SetParams>(b"snd_pcm_set_params\0")
                .map_err(|_| DEVICE)?,
            alsa.get::<Read>(b"snd_pcm_readi\0").map_err(|_| DEVICE)?,
            alsa.get::<Close>(b"snd_pcm_close\0").map_err(|_| DEVICE)?,
        )
    };
    let mut raw = ptr::null_mut();
    const CAPTURE: c_int = 1;
    const NONBLOCK: c_int = 1;
    const S16_LE: c_int = 2;
    const RW_INTERLEAVED: c_int = 3;
    active(cancel)?;
    // SAFETY: output pointer and NUL-terminated constant are valid for open.
    if unsafe { open(&mut raw, c"default".as_ptr(), CAPTURE, NONBLOCK) } < 0 || raw.is_null() {
        return Err(DEVICE.into());
    }
    let input = Device(raw, *close);
    active(cancel)?;
    // Mono signed 16-bit, allow ALSA software resampling to 16 kHz.
    // SAFETY: valid ALSA handle and documented format/access enum values.
    if unsafe {
        set(
            input.0,
            S16_LE,
            RW_INTERLEAVED,
            1,
            SAMPLE_RATE as u32,
            1,
            150_000,
        )
    } < 0
    {
        return Err("Микрофон не поддерживает запись 16 кГц. Проверьте настройки ALSA.".into());
    }
    let mut samples = vec![0i16; MAX_SAMPLES];
    let mut used = 0;
    let window = CaptureWindow::start();
    while used < MAX_SAMPLES {
        active(cancel)?;
        if !window.open()? {
            break;
        }
        let count = (MAX_SAMPLES - used).min(SAMPLE_RATE / 50);
        // SAFETY: one mono frame equals one i16. The synchronous read cannot
        // write beyond count frames or retain the pointer.
        let n = unsafe {
            read(
                input.0,
                samples[used..].as_mut_ptr().cast(),
                count as c_ulong,
            )
        };
        match n {
            0 | -11 | -4 => thread::sleep(Duration::from_millis(10)), // EAGAIN/EINTR
            n if n > 0 && n as usize <= count => used += n as usize,
            _ => return Err(FAILED.into()), // do not infer across a dropout
        }
    }
    active(cancel)?;
    if used < SAMPLE_RATE / 8 {
        return Err(FAILED.into());
    }
    samples.truncate(used);
    Ok(samples)
}
