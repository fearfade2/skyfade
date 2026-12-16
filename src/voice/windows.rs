//! Native WinMM capture. A single fixed-size buffer enforces the limit even
//! if the worker is descheduled. No callback or cross-thread header polling.
use super::{active, AtomicBool, CaptureWindow, MAX_SAMPLES, SAMPLE_RATE};
use std::{
    mem::{self, size_of},
    ptr, thread,
    time::Duration,
};
use windows_sys::Win32::Media::{
    Audio::{
        waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart,
        waveInUnprepareHeader, CALLBACK_NULL, HWAVEIN, WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM,
        WAVE_MAPPER,
    },
    MMSYSERR_NOERROR,
};

const HEADER_BYTES: u32 = size_of::<WAVEHDR>() as u32;
const DEVICE: &str = "Нет доступа к микрофону. Проверьте устройство записи и разрешения Windows.";
const FAILED: &str = "Запись прервалась. Проверьте микрофон и повторите.";

/// Raw pointers are private to the worker. After submission, only WinMM can
/// touch the buffers until reset and unprepare both complete.
struct Capture {
    input: HWAVEIN,
    header: *mut WAVEHDR,
    prepared: bool,
    samples: Vec<i16>,
}

impl Capture {
    fn release(&mut self) -> bool {
        if !self.prepared {
            return true;
        }
        // SAFETY: matching device/header pair, both still alive. Reset
        // synchronously returns pending buffers before we unprepare them.
        let reset_ok = unsafe { waveInReset(self.input) } == MMSYSERR_NOERROR;
        self.prepared = unsafe { waveInUnprepareHeader(self.input, self.header, HEADER_BYTES) }
            != MMSYSERR_NOERROR;
        reset_ok && !self.prepared
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.release();
        // SAFETY: this is the only owner of the handle.
        unsafe { waveInClose(self.input) };
        if self.prepared {
            // A broken driver that still claims ownership after reset must
            // never be given freed memory, even on the error path.
            mem::forget(mem::take(&mut self.samples));
        } else {
            // SAFETY: Box::into_raw below; no pending reference from WinMM.
            unsafe { drop(Box::from_raw(self.header)) };
        }
    }
}

pub(super) fn record(cancel: &AtomicBool) -> Result<Vec<i16>, String> {
    active(cancel)?;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE as u32,
        nAvgBytesPerSec: (SAMPLE_RATE * 2) as u32,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut samples = vec![0i16; MAX_SAMPLES];
    let header = Box::new(WAVEHDR {
        lpData: samples.as_mut_ptr().cast(),
        dwBufferLength: (MAX_SAMPLES * 2) as u32,
        ..Default::default()
    });
    let mut input = ptr::null_mut();
    // SAFETY: valid PCM format and device output, synchronous mode.
    if unsafe { waveInOpen(&mut input, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) }
        != MMSYSERR_NOERROR
    {
        return Err(DEVICE.into());
    }
    let mut cap = Capture {
        input,
        header: Box::into_raw(header),
        prepared: false,
        samples,
    };
    active(cancel)?;
    // SAFETY: stable header and sample allocations, kept until unprepare.
    if unsafe { waveInPrepareHeader(input, cap.header, HEADER_BYTES) } != MMSYSERR_NOERROR {
        return Err(DEVICE.into());
    }
    cap.prepared = true;
    active(cancel)?;
    // SAFETY: header prepared on this device. Drop also cleans up if
    // starting the device fails after queueing the header.
    if unsafe { waveInAddBuffer(input, cap.header, HEADER_BYTES) } != MMSYSERR_NOERROR
        || unsafe { waveInStart(input) } != MMSYSERR_NOERROR
    {
        return Err(DEVICE.into());
    }
    let window = CaptureWindow::start();
    while window.open()? {
        active(cancel)?;
        thread::sleep(Duration::from_millis(10));
    }
    if !cap.release() {
        return Err(FAILED.into());
    }
    active(cancel)?;
    // SAFETY: WinMM has returned the buffer. This is a packed field; take
    // its value by copy rather than referencing a potentially unaligned u32.
    let bytes = unsafe { (*cap.header).dwBytesRecorded } as usize;
    if bytes > MAX_SAMPLES * 2 || !bytes.is_multiple_of(2) || bytes / 2 < SAMPLE_RATE / 8 {
        return Err(FAILED.into());
    }
    cap.samples.truncate(bytes / 2);
    Ok(mem::take(&mut cap.samples))
}
