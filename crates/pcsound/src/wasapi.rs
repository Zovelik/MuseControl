//! WASAPI loopback: what the default output device plays, read in shared mode on a
//! thread of its own.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};

use crate::Feed;
use crate::convert::{MixFormat, Resampler, SampleKind, to_stereo};

/// The capture thread; stopped and joined when dropped.
pub struct Loopback {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The parts of a mix format the conversion needs.
///
/// # Safety
/// `f` points to a valid WAVEFORMATEX (and its extension when it says it has one).
unsafe fn mix_format(f: *const WAVEFORMATEX) -> Result<MixFormat> {
    // SAFETY: as the caller promises; fields are read unaligned (packed struct).
    let (tag, channels, rate, bits) = unsafe {
        (
            std::ptr::addr_of!((*f).wFormatTag).read_unaligned(),
            std::ptr::addr_of!((*f).nChannels).read_unaligned(),
            std::ptr::addr_of!((*f).nSamplesPerSec).read_unaligned(),
            std::ptr::addr_of!((*f).wBitsPerSample).read_unaligned(),
        )
    };
    // WAVE_FORMAT_EXTENSIBLE: the real format is the first field of the SubFormat GUID,
    // 24 bytes in (after the 18-byte header, valid bits and the channel mask).
    let format = if tag == 0xFFFE {
        // SAFETY: an extensible format is at least 40 bytes.
        unsafe { (f as *const u8).add(24).cast::<u32>().read_unaligned() }
    } else {
        u32::from(tag)
    };
    let kind = match (format, bits) {
        (3, 32) => SampleKind::F32,
        (1, 16) => SampleKind::I16,
        (1, 32) => SampleKind::I32,
        _ => bail!("format de son non pris en charge (format {format}, {bits} bits)"),
    };
    if channels == 0 {
        bail!("format de son sans canal");
    }
    Ok(MixFormat {
        kind,
        channels,
        rate,
    })
}

impl Loopback {
    /// Opens the default output in loopback and starts reading it. Errors (no output
    /// device, format) are reported here, before any thread runs.
    pub fn start() -> Result<(Self, Arc<Feed>)> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<Arc<Feed>>>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let thread = std::thread::Builder::new()
            .name("pcsound capture".into())
            .spawn(move || {
                // SAFETY: COM is initialised and released on this thread only.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                if let Err(e) = run(&stop_t, &ready_tx) {
                    let _ = ready_tx.send(Err(e));
                }
                // SAFETY: matches the CoInitializeEx above.
                unsafe { CoUninitialize() };
            })
            .context("fil de capture")?;
        let feed = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .context("la capture du son ne démarre pas")??;
        Ok((
            Self {
                stop,
                thread: Some(thread),
            },
            feed,
        ))
    }
}

fn run(stop: &AtomicBool, ready: &std::sync::mpsc::Sender<Result<Arc<Feed>>>) -> Result<()> {
    // SAFETY: plain WASAPI calls on interfaces created and used on this thread; the
    // buffers returned by GetBuffer are read before ReleaseBuffer.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .context("périphériques audio")?;
        let device = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .context("aucune sortie son par défaut")?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).context("client audio")?;
        let wf = client.GetMixFormat().context("format de la sortie son")?;
        let fmt = mix_format(wf);
        // 200 ms of buffer in hundreds of nanoseconds.
        let init = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            2_000_000,
            0,
            wf,
            None,
        );
        CoTaskMemFree(Some(wf as *const _));
        let fmt = fmt?;
        init.context("ouverture de la capture")?;
        let capture: IAudioCaptureClient = client.GetService().context("capture")?;
        let rate = fmt.stream_rate();
        let feed = Arc::new(Feed::new(rate));
        let mut resampler = Resampler::new(fmt.rate, rate);
        client.Start().context("démarrage de la capture")?;
        let _ = ready.send(Ok(feed.clone()));

        let frame_bytes = fmt.bytes_per_frame();
        let mut out = Vec::new();
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
            while capture.GetNextPacketSize().unwrap_or(0) > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }
                let len = frames as usize * frame_bytes;
                let stereo = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    vec![[0.0f32; 2]; frames as usize]
                } else {
                    to_stereo(std::slice::from_raw_parts(data, len), &fmt)
                };
                let _ = capture.ReleaseBuffer(frames);
                out.clear();
                resampler.run(&stereo, &mut out);
                feed.push(&out);
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}
