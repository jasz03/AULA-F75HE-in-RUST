//! Listens to what the PC is playing, not to the microphone. Nothing is recorded.

use std::{io, ptr, slice};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
};

/// Samples per second, as Windows is asked to deliver them.
pub const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// The 32-bit floating point format.
const FLOAT: u16 = 3;
/// How much sound Windows keeps for us, in units of 100 ns.
const BUFFER: i64 = 2_000_000;

/// Returns the sound played since the last call, both channels mixed to one.
pub type Listener = Box<dyn FnMut() -> io::Result<Vec<f32>>>;

/// Starts listening to the default output device.
#[allow(unsafe_code)]
pub fn listen() -> io::Result<Listener> {
    let frame = CHANNELS * 4;
    let format = WAVEFORMATEX {
        wFormatTag: FLOAT,
        nChannels: CHANNELS,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * u32::from(frame),
        nBlockAlign: frame,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // SAFETY: COM is started on this thread first, and `format` outlives the call that
    // reads it. The interfaces are reference counted.
    let (client, capture) = unsafe {
        // Fails harmlessly if the thread already uses COM.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        (client, capture)
    };
    Ok(Box::new(move || {
        // Capture works only while the client is alive.
        let _ = &client;
        Ok(read(&capture)?)
    }))
}

#[allow(unsafe_code)]
fn read(capture: &IAudioCaptureClient) -> windows::core::Result<Vec<f32>> {
    let mut mixed = Vec::new();
    // SAFETY: Windows hands out `frames` frames of two floats at `data`, valid until the
    // buffer is released. They are copied before that.
    unsafe {
        while capture.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (ptr::null_mut(), 0, 0);
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            if silent || data.is_null() {
                mixed.resize(mixed.len() + frames as usize, 0.0);
            } else {
                let count = frames as usize * usize::from(CHANNELS);
                let samples = slice::from_raw_parts(data.cast::<f32>(), count);
                mixed.extend(
                    samples
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|[l, r]| (l + r) / 2.0),
                );
            }
            capture.ReleaseBuffer(frames)?;
        }
    }
    Ok(mixed)
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Duration};

    #[test]
    #[ignore = "listens to the real sound output"]
    fn hears_the_real_sound_output() {
        let mut listener = super::listen().unwrap();
        let (mut count, mut peak) = (0, 0.0f32);
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(50));
            let samples = listener().unwrap();
            count += samples.len();
            peak = samples.iter().fold(peak, |peak, s| peak.max(s.abs()));
        }
        println!("{count} samples in 2 s, peak {peak}");
    }
}
