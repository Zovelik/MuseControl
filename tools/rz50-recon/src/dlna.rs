//! DLNA playback tests: a file, and a live stream with latency measured by ear.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use eiscp::{Connection, Incoming};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

use crate::http_serve::{self, Content, Event, LiveFormat};
use crate::out::Out;
use crate::upnp::{self, AVTRANSPORT, Device};

fn mime_for(path: &Path) -> Result<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    Ok(match ext.as_str() {
        "flac" => "audio/flac",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/mp4",
        other => bail!("unknown extension {other:?}: use a .flac, .mp3 or .wav file"),
    })
}

fn didl(title: &str, url: &str, mime: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
<item id=\"1\" parentID=\"0\" restricted=\"1\"><dc:title>{}</dc:title>\
<upnp:class>object.item.audioItem.musicTrack</upnp:class>\
<res protocolInfo=\"http-get:*:{}:*\">{}</res></item></DIDL-Lite>",
        esc(title),
        esc(mime),
        esc(url)
    )
}

async fn renderer(out: &Out, host: IpAddr, url: Option<&str>) -> Result<Device> {
    let dev = match url {
        Some(u) => upnp::fetch_device(u).await?,
        None => {
            out.line(&format!("Looking for the DLNA renderer at {host}..."));
            upnp::find_renderer(Some(host), Duration::from_secs(4)).await?
        }
    };
    out.line(&format!(
        "Renderer: {} ({} {})",
        dev.friendly_name, dev.manufacturer, dev.model_name
    ));
    Ok(dev)
}

pub async fn stop(out: &Out, host: IpAddr, url: Option<&str>) -> Result<()> {
    let dev = renderer(out, host, url).await?;
    let av = dev.service(AVTRANSPORT).context("no AVTransport")?;
    upnp::soap(av, "Stop", &[("InstanceID", "0")]).await?;
    out.line("Stopped.");
    Ok(())
}

pub async fn play_file(
    out: &Out,
    host: IpAddr,
    url: Option<&str>,
    file: &Path,
    no_length: bool,
    port: u16,
) -> Result<()> {
    let mime = mime_for(file)?;
    let size = std::fs::metadata(file)
        .with_context(|| format!("cannot read {}", file.display()))?
        .len();
    let content = Content::File {
        path: file.to_owned(),
        mime: mime.into(),
        no_length,
    };
    let title = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("rz50-recon")
        .to_owned();
    out.line(&format!(
        "File: {} ({mime}, {size} bytes, {})",
        file.display(),
        if no_length {
            "served WITHOUT length"
        } else {
            "served with length"
        }
    ));
    let label = format!(
        "dlna-play {} {}",
        mime,
        if no_length {
            "no-length"
        } else {
            "with length"
        }
    );
    session(out, host, url, content, &title, mime, port, &label).await
}

pub async fn play_live(
    out: &Out,
    host: IpAddr,
    url: Option<&str>,
    format: LiveFormat,
    every: u64,
    port: u16,
) -> Result<()> {
    let content = Content::Live {
        format,
        every: Duration::from_secs(every.max(2)),
    };
    let mime = format.mime();
    out.line(&format!(
        "Live stream {mime}: silence with a 1 kHz beep every {every} s. Press Enter each time you HEAR a beep."
    ));
    session(
        out,
        host,
        url,
        content,
        "rz50-recon live",
        &mime,
        port,
        &format!("dlna-live {mime}"),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn session(
    out: &Out,
    host: IpAddr,
    renderer_url: Option<&str>,
    content: Content,
    title: &str,
    mime: &str,
    port: u16,
    label: &str,
) -> Result<()> {
    let dev = renderer(out, host, renderer_url).await?;
    let av = dev
        .service(AVTRANSPORT)
        .context("no AVTransport service")?
        .clone();
    let local = http_serve::local_ip_towards(host)?;
    let (tx, mut events) = mpsc::unbounded_channel();
    let server = http_serve::start(local, port, content, tx).await?;
    let url = format!("http://{}{}", server.addr, server.url_path);
    out.line(&format!(
        "Serving {url} (allow rz50-recon in the firewall if Windows asks)"
    ));

    // eISCP in parallel: what the receiver pushes while it plays (title, format, source...).
    let mut iscp = Connection::connect(
        SocketAddr::new(host, eiscp::DEFAULT_PORT),
        Duration::from_secs(3),
    )
    .await
    .ok();

    let _ = upnp::soap(&av, "Stop", &[("InstanceID", "0")]).await;
    let meta = didl(title, &url, mime);
    let t_set = Instant::now();
    if let Err(e) = upnp::soap(
        &av,
        "SetAVTransportURI",
        &[
            ("InstanceID", "0"),
            ("CurrentURI", &url),
            ("CurrentURIMetaData", &meta),
        ],
    )
    .await
    {
        out.line(&format!(
            "SetAVTransportURI with metadata failed: {e}; retrying without metadata"
        ));
        upnp::soap(
            &av,
            "SetAVTransportURI",
            &[
                ("InstanceID", "0"),
                ("CurrentURI", &url),
                ("CurrentURIMetaData", ""),
            ],
        )
        .await?;
    }
    out.line(&format!(
        "SetAVTransportURI ok in {} ms",
        t_set.elapsed().as_millis()
    ));
    let t_play = Instant::now();
    upnp::soap(&av, "Play", &[("InstanceID", "0"), ("Speed", "1")]).await?;
    out.line(&format!("{} Play sent. Press Enter when you hear sound (live: at each beep); type q + Enter (or Ctrl+C) to stop.", Out::now()));

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut poll = tokio::time::interval(Duration::from_millis(250));
    let mut last_state = String::new();
    let mut t_playing: Option<Duration> = None;
    let mut heard: Vec<Duration> = Vec::new();
    let mut beeps: Vec<Instant> = Vec::new();
    let mut latencies: Vec<Duration> = Vec::new();
    let mut was_playing = false;
    // Ctrl+C (or closing the console on Windows) ends the session like q: the report is still written.
    let interrupt = interrupted();
    tokio::pin!(interrupt);

    loop {
        tokio::select! {
            _ = &mut interrupt => {
                out.line("Interrupted: stopping playback and writing the report.");
                break;
            }
            _ = poll.tick() => {
                if let Ok(info) = upnp::soap(&av, "GetTransportInfo", &[("InstanceID", "0")]).await {
                    let state = format!("{} / {}", info.get("CurrentTransportState").cloned().unwrap_or_default(),
                        info.get("CurrentTransportStatus").cloned().unwrap_or_default());
                    if state != last_state {
                        out.line(&format!("{} +{:.2} s transport: {state}", Out::now(), t_play.elapsed().as_secs_f32()));
                        if state.starts_with("PLAYING") && t_playing.is_none() {
                            t_playing = Some(t_play.elapsed());
                            was_playing = true;
                        }
                        if was_playing && state.starts_with("STOPPED") {
                            out.line("Playback stopped.");
                            break;
                        }
                        last_state = state;
                    }
                }
            }
            ev = events.recv() => match ev {
                Some(Event::Log(l)) => out.line(&format!("{} {l}", Out::now())),
                Some(Event::Beep { conn, n, at }) => {
                    out.log_only(&format!("beep {n} on http #{conn}"));
                    beeps.push(at);
                }
                None => {}
            },
            msg = async { match iscp.as_mut() { Some(c) => c.recv().await, None => std::future::pending().await } } => {
                match msg {
                    Some(Incoming::Message(m)) => out.line(&format!("{} eISCP <- {m}", Out::now())),
                    Some(Incoming::Closed(_)) | None => iscp = None,
                    _ => {}
                }
            }
            line = stdin.next_line() => {
                let Some(line) = line? else { break };
                if line.trim().eq_ignore_ascii_case("q") { break }
                let now = Instant::now();
                heard.push(t_play.elapsed());
                match beeps.iter().rfind(|b| **b <= now) {
                    Some(b) => {
                        let lat = now - *b;
                        latencies.push(lat);
                        out.line(&format!("heard: {:.2} s after the beep left the PC", lat.as_secs_f32()));
                    }
                    None => out.line(&format!("heard: {:.2} s after Play", t_play.elapsed().as_secs_f32())),
                }
            }
        }
    }
    let _ = upnp::soap(&av, "Stop", &[("InstanceID", "0")]).await;

    let mut md = format!(
        "## {label}\n\n- Renderer: {} ({})\n- URL: {url}\n",
        dev.friendly_name, dev.model_name
    );
    match t_playing {
        Some(t) => md += &format!("- PLAYING reported {:.2} s after Play\n", t.as_secs_f32()),
        None => md += "- The renderer never reported PLAYING\n",
    }
    if let Some(first) = heard.first() {
        md += &format!(
            "- First sound heard {:.2} s after Play (includes reaction time, about 0.2 s)\n",
            first.as_secs_f32()
        );
    }
    if !latencies.is_empty() {
        let avg = latencies.iter().sum::<Duration>() / latencies.len() as u32;
        md += &format!(
            "- Live latency over {} beeps: average {:.2} s, values {}\n",
            latencies.len(),
            avg.as_secs_f32(),
            latencies
                .iter()
                .map(|l| format!("{:.2}", l.as_secs_f32()))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    out.line(&format!("\n{md}"));
    let name = format!("{}.md", label.replace([' ', '/', ';', '='], "-"));
    out.append(&name, &format!("{md}\n"))?;
    Ok(())
}

/// Resolves on Ctrl+C, and on Windows also when the console window is closed
/// (Windows then leaves a few seconds to finish).
async fn interrupted() {
    #[cfg(windows)]
    if let Ok(mut close) = tokio::signal::windows::ctrl_close() {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = close.recv() => {}
        }
        return;
    }
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}
