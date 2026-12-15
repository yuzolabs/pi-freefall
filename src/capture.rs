use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

const SAMPLE_RATE: u32 = 16_000;
const MAX_DURATION: Duration = Duration::from_secs(60);
const MAX_SAMPLES: usize = SAMPLE_RATE as usize * MAX_DURATION.as_secs() as usize;

const MONO_PCM: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: WAVE_FORMAT_PCM as u16,
    nChannels: 1,
    nSamplesPerSec: SAMPLE_RATE,
    nAvgBytesPerSec: SAMPLE_RATE * 2,
    nBlockAlign: 2,
    wBitsPerSample: 16,
    cbSize: 0,
};

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // Created only after successful initialization on this thread, including S_FALSE.
        unsafe { CoUninitialize() }
    }
}

struct RunningStream(IAudioClient);

impl Drop for RunningStream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Stop();
        }
    }
}

/// Call on a dedicated thread to capture up to 60 seconds of 16 kHz mono PCM.
pub fn record(stop: &AtomicBool) -> Result<Vec<i16>, String> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    capture_microphone(stop).map_err(|error| format!("WASAPI microphone capture failed: {error}"))
}

fn capture_microphone(stop: &AtomicBool) -> windows::core::Result<Vec<i16>> {
    // All COM interfaces are local and drop before the apartment.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let _apartment = ComApartment;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)? };
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
    // The shared audio engine handles channel mixing and sample rate conversion.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            1_000_000, // 100 ms in 100 ns units
            0,
            &MONO_PCM,
            None,
        )?;
    }
    let capture: IAudioCaptureClient = unsafe { client.GetService()? };
    let mut samples = Vec::with_capacity(MAX_SAMPLES);
    if stop.load(Ordering::Relaxed) {
        return Ok(samples);
    }
    unsafe { client.Start()? };
    let _stream = RunningStream(client);
    let start = Instant::now();
    while !stop.load(Ordering::Relaxed)
        && start.elapsed() < MAX_DURATION
        && samples.len() < MAX_SAMPLES
    {
        if unsafe { capture.GetNextPacketSize()? } == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let mut data = std::ptr::null_mut();
        let mut frames = 0;
        let mut flags = 0;
        unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
        if frames == 0 {
            unsafe { capture.ReleaseBuffer(0)? };
            continue;
        }
        // GetBuffer supplies one PCM16 value per frame until ReleaseBuffer.
        // Silent packets need not have a readable data pointer.
        unsafe {
            append_packet(&mut samples, data, frames as usize, flags);
            capture.ReleaseBuffer(frames)?;
        }
    }
    Ok(samples)
}

unsafe fn append_packet(samples: &mut Vec<i16>, data: *const u8, frames: usize, flags: u32) {
    let count = frames.min(MAX_SAMPLES - samples.len());
    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
        samples.resize(samples.len() + count, 0);
    } else {
        let pcm = unsafe { std::slice::from_raw_parts(data.cast::<[u8; 2]>(), count) };
        samples.extend(pcm.iter().copied().map(i16::from_le_bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_cancelled_recording_is_empty() {
        assert_eq!(record(&AtomicBool::new(true)), Ok(Vec::new()));
    }

    #[test]
    fn preserves_signed_pcm_and_silent_frames_in_order() {
        let mut samples = Vec::new();
        let pcm = [0, 128, 255, 127, 255, 255];
        unsafe {
            append_packet(&mut samples, pcm.as_ptr(), 3, 0);
            append_packet(
                &mut samples,
                std::ptr::null(),
                2,
                AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 | 1,
            );
        }
        assert_eq!(samples, [i16::MIN, i16::MAX, -1, 0, 0]);
    }

    #[test]
    fn trims_last_packet_at_sixty_seconds() {
        let mut samples = vec![0; 959_999];
        unsafe { append_packet(&mut samples, [42, 0, 43, 0].as_ptr(), 2, 0) };
        assert_eq!(samples.len(), 960_000);
        assert_eq!(samples.last(), Some(&42));
    }
}
