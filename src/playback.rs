use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

/// WASAPI playback stays on the thread that created the stream.
pub struct Playback {
    render: IAudioRenderClient,
    client: IAudioClient,
    capacity: u32,
    started: bool,
    // Fields drop in declaration order. Release both interfaces before COM.
    _apartment: ComApartment,
}

fn pcm_format(rate: u32) -> Result<WAVEFORMATEX, String> {
    let bytes_per_second = rate
        .checked_mul(2)
        .filter(|&n| n != 0)
        .ok_or_else(|| format!("Invalid PCM sample rate: {rate}"))?;
    Ok(WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: bytes_per_second,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    })
}

fn wait_for_buffer<T>(
    stop: &AtomicBool,
    mut poll: impl FnMut() -> Result<Option<T>, String>,
) -> Result<Option<T>, String> {
    while !stop.load(Ordering::Acquire) {
        if let Some(value) = poll()? {
            return Ok(Some(value));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(None)
}

impl Playback {
    /// Open the default output for mono signed 16-bit PCM at the given rate in Hz.
    pub fn new(rate: u32) -> Result<Self, String> {
        let format = pcm_format(rate)?;
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|e| format!("Playback COM initialization failed: {e}"))?;
            let apartment = ComApartment;
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio device enumeration failed: {e}"))?;
            let device = devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|e| format!("Default audio output unavailable: {e}"))?;
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Audio client activation failed: {e}"))?;
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    1_000_000, // 100 ms in 100 ns units
                    0,
                    &format,
                    None,
                )
                .map_err(|e| format!("WASAPI initialization failed at {rate} Hz: {e}"))?;
            let capacity = client
                .GetBufferSize()
                .map_err(|e| format!("WASAPI buffer size unavailable: {e}"))?;
            let render = client
                .GetService()
                .map_err(|e| format!("WASAPI render service unavailable: {e}"))?;
            Ok(Self {
                render,
                client,
                capacity,
                started: false,
                _apartment: apartment,
            })
        }
    }

    fn padding(&self) -> Result<u32, String> {
        unsafe { self.client.GetCurrentPadding() }
            .map_err(|e| format!("WASAPI padding query failed: {e}"))
    }

    /// Queue samples in order. Cancellation discards pending audio and returns success.
    pub fn write(&mut self, mut samples: &[i16], stop: &AtomicBool) -> Result<(), String> {
        while !samples.is_empty() {
            let Some(available) = wait_for_buffer(stop, || {
                let free = self.capacity.saturating_sub(self.padding()?);
                Ok((free > 0).then_some(free))
            })?
            else {
                return self.stop_and_reset();
            };
            let (chunk, rest) = samples.split_at(samples.len().min(available as usize));
            let frames = chunk.len() as u32;
            unsafe {
                let buffer = self
                    .render
                    .GetBuffer(frames)
                    .map_err(|e| format!("WASAPI buffer acquisition failed: {e}"))?;
                // Mono PCM has exactly one i16 per frame. Release before starting or waiting.
                std::ptr::copy_nonoverlapping(
                    chunk.as_ptr().cast::<u8>(),
                    buffer,
                    std::mem::size_of_val(chunk),
                );
                self.render
                    .ReleaseBuffer(frames, 0)
                    .map_err(|e| format!("WASAPI buffer submission failed: {e}"))?;
                if !self.started {
                    self.client
                        .Start()
                        .map_err(|e| format!("WASAPI start failed: {e}"))?;
                    self.started = true;
                }
            }
            samples = rest;
        }
        Ok(())
    }

    /// Drain queued audio unless cancellation requests an immediate stop.
    pub fn finish(&mut self, stop: &AtomicBool) -> Result<(), String> {
        if self.started {
            wait_for_buffer(stop, || Ok((self.padding()? == 0).then_some(())))?;
            self.stop_and_reset()?;
        }
        Ok(())
    }

    fn stop_and_reset(&mut self) -> Result<(), String> {
        if self.started {
            unsafe { self.client.Stop() }.map_err(|e| format!("WASAPI stop failed: {e}"))?;
            self.started = false;
            unsafe { self.client.Reset() }.map_err(|e| format!("WASAPI reset failed: {e}"))?;
        }
        Ok(())
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        if self.started {
            let _ = unsafe { self.client.Stop() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_pcm_uses_two_bytes_per_frame() {
        let format = pcm_format(24_000).unwrap();
        let layout = (
            format.nChannels,
            format.wBitsPerSample,
            format.nBlockAlign,
            format.nSamplesPerSec,
            format.nAvgBytesPerSec,
        );
        assert_eq!(layout, (1, 16, 2, 24_000, 48_000));
        assert!(Playback::new(0).is_err());
        assert!(Playback::new(u32::MAX).is_err());
    }

    #[test]
    fn cancellation_interrupts_a_full_buffer() {
        let stop = AtomicBool::new(false);
        let result = wait_for_buffer(&stop, || {
            assert!(!stop.swap(true, Ordering::Release));
            Ok(None::<u32>)
        });
        assert_eq!(result, Ok(None));
    }

    #[test]
    fn buffer_wait_returns_available_frames_or_device_error() {
        let stop = AtomicBool::new(false);
        let mut frames = [None, Some(42)].into_iter();
        assert_eq!(
            wait_for_buffer(&stop, || Ok(frames.next().unwrap())),
            Ok(Some(42))
        );
        let error = wait_for_buffer::<()>(&stop, || Err("device lost".into()));
        assert_eq!(error, Err("device lost".into()));
    }
}
