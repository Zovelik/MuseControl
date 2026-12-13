//! WASAPI loopback: what an output device (the default one, or one chosen by its id)
//! plays, read in shared mode on a thread of its own; and the list of output devices.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{HSTRING, PWSTR};

use crate::{Feed, Output};

/// Runs `f` with COM set up on this thread (and released after, when this call set it
/// up).
fn with_com<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    // SAFETY: balanced with CoUninitialize below when it succeeded.
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let r = f();
    if init.is_ok() {
        // SAFETY: matches the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    r
}

/// A COM string, copied and freed.
///
/// # Safety
/// `p` was allocated by COM (or is null).
unsafe fn take_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// The active output devices, the default one first.
pub fn outputs() -> Result<Vec<Output>> {
    with_com(|| {
        // SAFETY: plain MMDevice calls on interfaces created and used here.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .context("périphériques audio")?;
            let default_id = devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .and_then(|d| d.GetId())
                .map(|p| take_string(p))
                .unwrap_or_default();
            let all = devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                .context("sorties son")?;
            let mut list = Vec::new();
            for i in 0..all.GetCount()? {
                let d = all.Item(i)?;
                let id = take_string(d.GetId()?);
                let name = d
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                list.push(Output {
                    default: id == default_id,
                    name: if name.is_empty() { id.clone() } else { name },
                    id,
                });
            }
            list.sort_by_key(|o| !o.default);
            Ok(list)
        }
    })
}

/// The device with this id, or the default output.
///
/// # Safety
/// COM is set up on this thread.
unsafe fn device(devices: &IMMDeviceEnumerator, id: Option<&str>) -> Result<IMMDevice> {
    // SAFETY: as the caller promises.
    unsafe {
        match id {
            Some(id) => devices
                .GetDevice(&HSTRING::from(id))
                .context("cette sortie son n'est plus là"),
            None => devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .context("aucune sortie son par défaut"),
        }
    }
}
use crate::convert::{MixFormat, Resampler, SampleKind, to_stereo};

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

/// The capture thread; stopped and joined when dropped.
pub struct Loopback {
    stop: Arc<AtomicBool>,
    /// Set when the chosen output went away and Windows' default one is captured instead.
    fell_back: Arc<AtomicBool>,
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

/// What the thread was asked to capture.
struct Job {
    /// `None`: Windows' default output, followed when it changes.
    device_id: Option<String>,
    /// The stream's buffer: given when switching outputs, so the stream goes on.
    feed: Option<Arc<Feed>>,
}

impl Loopback {
    /// Opens an output (`None`: Windows' default one, followed when it changes) in
    /// loopback and starts reading it into `feed` (a new one at the device's rate when
    /// `None`). A chosen output that is not there is replaced by the default one, and
    /// [`Loopback::fell_back`] says so. Errors are reported here.
    pub fn start(device_id: Option<String>, feed: Option<Arc<Feed>>) -> Result<(Self, Arc<Feed>)> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<Arc<Feed>>>();
        let stop = Arc::new(AtomicBool::new(false));
        let fell_back = Arc::new(AtomicBool::new(false));
        let (stop_t, fell_t) = (stop.clone(), fell_back.clone());
        let job = Job { device_id, feed };
        let thread = std::thread::Builder::new()
            .name("pcsound capture".into())
            .spawn(move || {
                let r = with_com(|| run(job, &stop_t, &fell_t, &ready_tx));
                if let Err(e) = r {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .context("fil de capture")?;
        let feed = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .context("la capture du son ne démarre pas")??;
        Ok((
            Self {
                stop,
                fell_back,
                thread: Some(thread),
            },
            feed,
        ))
    }

    pub fn fell_back(&self) -> bool {
        self.fell_back.load(Ordering::SeqCst)
    }
}

/// Why one device's capture ended.
enum Ended {
    Stopped,
    /// Windows' default output changed, or the device went away: open again.
    Reopen,
}

fn run(
    job: Job,
    stop: &AtomicBool,
    fell_back: &AtomicBool,
    ready: &std::sync::mpsc::Sender<Result<Arc<Feed>>>,
) -> Result<()> {
    // SAFETY: plain MMDevice calls on an interface created and used on this thread.
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .context("périphériques audio")?;
    let mut feed = job.feed;
    let mut chosen = job.device_id;
    let mut first = true;
    loop {
        // SAFETY: COM is set up on this thread.
        let dev = match unsafe { device(&devices, chosen.as_deref()) } {
            Ok(d) => d,
            Err(_) if chosen.is_some() => {
                // The chosen output is not there (unplugged): the default one instead.
                chosen = None;
                fell_back.store(true, Ordering::SeqCst);
                continue;
            }
            Err(e) if first => return Err(e),
            Err(_) => {
                // No output at all for now: the stream plays silence meanwhile.
                std::thread::sleep(Duration::from_millis(500));
                if stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                continue;
            }
        };
        // SAFETY: as above; the device was made on this thread.
        let opened = unsafe { open(&dev, feed.clone()) };
        let (client, capture, fmt, f) = match opened {
            Ok(x) => x,
            Err(e) if first => return Err(e),
            Err(_) => {
                std::thread::sleep(Duration::from_millis(500));
                if stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                continue;
            }
        };
        if first {
            let _ = ready.send(Ok(f.clone()));
            first = false;
        }
        feed = Some(f.clone());
        // SAFETY: as above.
        let opened_id = unsafe { dev.GetId().map(|p| take_string(p)).unwrap_or_default() };
        let follow = chosen.is_none();
        // SAFETY: as above.
        let ended = unsafe {
            pump(
                &devices, &client, &capture, &fmt, &f, stop, follow, &opened_id,
            )
        };
        // SAFETY: as above.
        let _ = unsafe { client.Stop() };
        match ended {
            Ended::Stopped => return Ok(()),
            Ended::Reopen => {
                // A chosen output that went away: the default one from now on.
                if chosen.is_some() {
                    // SAFETY: as above.
                    let still_there = unsafe { device(&devices, chosen.as_deref()) }.is_ok();
                    if !still_there {
                        chosen = None;
                        fell_back.store(true, Ordering::SeqCst);
                    }
                }
            }
        }
    }
}

/// Opens a device in loopback, reading into `feed` (a new one when `None`).
///
/// # Safety
/// COM is set up on this thread, where `dev` was made.
unsafe fn open(
    dev: &IMMDevice,
    feed: Option<Arc<Feed>>,
) -> Result<(IAudioClient, IAudioCaptureClient, MixFormat, Arc<Feed>)> {
    // SAFETY: as the caller promises.
    unsafe {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).context("client audio")?;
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
        let feed = feed.unwrap_or_else(|| Arc::new(Feed::new(fmt.stream_rate())));
        client.Start().context("démarrage de la capture")?;
        Ok((client, capture, fmt, feed))
    }
}

/// Moves the device's sound into the feed until stopped, or until the device should
/// be opened again.
///
/// # Safety
/// COM is set up on this thread, where the interfaces were made.
#[allow(clippy::too_many_arguments)]
unsafe fn pump(
    devices: &IMMDeviceEnumerator,
    client: &IAudioClient,
    capture: &IAudioCaptureClient,
    fmt: &MixFormat,
    feed: &Feed,
    stop: &AtomicBool,
    follow_default: bool,
    opened_id: &str,
) -> Ended {
    let _ = client;
    // The device's rate to the stream's (which stays the same across devices).
    let mut resampler = Resampler::new(fmt.rate, feed.rate());
    let frame_bytes = fmt.bytes_per_frame();
    let mut out = Vec::new();
    let mut checked = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
        if follow_default && checked.elapsed() >= Duration::from_millis(500) {
            checked = Instant::now();
            // SAFETY: as the caller promises.
            let now = unsafe {
                devices
                    .GetDefaultAudioEndpoint(eRender, eConsole)
                    .and_then(|d| d.GetId())
                    .map(|p| take_string(p))
            };
            if now.is_ok_and(|id| id != opened_id) {
                return Ended::Reopen;
            }
        }
        loop {
            // SAFETY: as the caller promises; the buffer is read before ReleaseBuffer.
            unsafe {
                let size = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    // Unplugged, or the format changed.
                    Err(_) => return Ended::Reopen,
                };
                if size == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .is_err()
                {
                    return Ended::Reopen;
                }
                let len = frames as usize * frame_bytes;
                let stereo = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    vec![[0.0f32; 2]; frames as usize]
                } else {
                    to_stereo(std::slice::from_raw_parts(data, len), fmt)
                };
                let _ = capture.ReleaseBuffer(frames);
                out.clear();
                resampler.run(&stereo, &mut out);
                feed.push(&out);
            }
        }
    }
    Ended::Stopped
}
