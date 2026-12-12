//! Phase 0 reconnaissance tool for the Onkyo TX-RZ50.
//!
//! Throwaway prototype: it answers the open questions about the real receiver
//! (eISCP commands, DLNA renderer, Chromecast/AirPlay, latency) before the real
//! core and UI are written. Every result is also written under `recon-out/`.

mod dlna;
mod eiscp_cmds;
mod http_serve;
mod mdns;
mod out;
mod upnp;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "rz50-recon",
    version,
    about = "Phase 0 reconnaissance of the TX-RZ50 (eISCP, DLNA, mDNS)"
)]
struct Cli {
    /// Receiver IP address. Found by eISCP discovery when left out.
    #[arg(long, global = true)]
    host: Option<IpAddr>,
    /// UPnP description URL of the renderer, when SSDP finds nothing (e.g. http://IP:8080/desc.xml).
    #[arg(long, global = true)]
    renderer_url: Option<String>,
    /// Folder for logs and reports.
    #[arg(long, global = true, default_value = "recon-out")]
    out: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Runs every automatic test and writes recon-out/report.md.
    Auto {
        /// Skip the eISCP command scan (the longest step, about 3 minutes).
        #[arg(long)]
        no_scan: bool,
    },
    /// Finds eISCP devices by UDP broadcast.
    Discover {
        /// Broadcast addresses (default 255.255.255.255); give your subnet's, e.g. 192.168.1.255.
        #[arg(long)]
        broadcast: Vec<Ipv4Addr>,
        #[arg(long, default_value_t = 3)]
        wait: u64,
    },
    /// Prints everything the receiver pushes; type commands (e.g. MVLQSTN, MVLUP) to send them.
    Monitor,
    /// Sends commands (e.g. PWRQSTN MVL20) and prints what comes back.
    Send {
        commands: Vec<String>,
        /// Seconds to keep listening after the last command.
        #[arg(long, default_value_t = 2)]
        wait: u64,
    },
    /// Sends QSTN for every command of the catalogue and records the answers.
    Scan {
        /// Extra 3-letter commands to try, comma-separated.
        #[arg(long, value_delimiter = ',')]
        extra: Vec<String>,
        /// Milliseconds to wait for each answer.
        #[arg(long, default_value_t = 1200)]
        timeout_ms: u64,
    },
    /// How many eISCP connections the receiver accepts at once.
    Connections {
        #[arg(long, default_value_t = 6)]
        max: usize,
    },
    /// SSDP search, UPnP description and audio formats of the renderer.
    Ssdp {
        #[arg(long, default_value_t = 4)]
        wait: u64,
    },
    /// mDNS browse: Chromecast, AirPlay, Spotify Connect...
    Mdns {
        #[arg(long, default_value_t = 5)]
        wait: u64,
    },
    /// Plays a local file on the receiver through DLNA and measures the start delay.
    DlnaPlay {
        file: PathBuf,
        /// Serve the file without Content-Length (chunked), as a live stream would be.
        #[arg(long)]
        no_length: bool,
        /// Local HTTP port (0 = any). Fix it to allow it once in the firewall.
        #[arg(long, default_value_t = 0)]
        http_port: u16,
    },
    /// Streams live PCM (WAV or L16) with a beep every few seconds to measure latency.
    DlnaLive {
        #[arg(long, value_enum, default_value_t = http_serve::LiveFormat::Wav)]
        format: http_serve::LiveFormat,
        /// Seconds between beeps.
        #[arg(long, default_value_t = 4)]
        every: u64,
        #[arg(long, default_value_t = 0)]
        http_port: u16,
    },
    /// Stops DLNA playback on the receiver.
    DlnaStop,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let out = out::Out::new(&cli.out)?;
    match cli.cmd {
        Cmd::Discover { broadcast, wait } => {
            eiscp_cmds::discover(&out, &broadcast, Duration::from_secs(wait)).await?;
        }
        Cmd::Auto { no_scan } => auto(&out, cli.host, no_scan).await?,
        Cmd::Monitor => eiscp_cmds::monitor(&out, resolve(&out, cli.host).await?).await?,
        Cmd::Send { commands, wait } => {
            let addr = resolve(&out, cli.host).await?;
            eiscp_cmds::send(&out, addr, &commands, Duration::from_secs(wait)).await?;
        }
        Cmd::Scan { extra, timeout_ms } => {
            let addr = resolve(&out, cli.host).await?;
            eiscp_cmds::scan(&out, addr, &extra, Duration::from_millis(timeout_ms)).await?;
        }
        Cmd::Connections { max } => {
            eiscp_cmds::connections(&out, resolve(&out, cli.host).await?, max).await?;
        }
        Cmd::Ssdp { wait } => {
            upnp::survey(&out, cli.host, Duration::from_secs(wait)).await?;
        }
        Cmd::Mdns { wait } => {
            mdns::browse(&out, cli.host, Duration::from_secs(wait)).await?;
        }
        Cmd::DlnaPlay {
            file,
            no_length,
            http_port,
        } => {
            let host = host_ip(&out, cli.host).await?;
            dlna::play_file(
                &out,
                host,
                cli.renderer_url.as_deref(),
                &file,
                no_length,
                http_port,
            )
            .await?;
        }
        Cmd::DlnaLive {
            format,
            every,
            http_port,
        } => {
            let host = host_ip(&out, cli.host).await?;
            dlna::play_live(
                &out,
                host,
                cli.renderer_url.as_deref(),
                format,
                every,
                http_port,
            )
            .await?;
        }
        Cmd::DlnaStop => {
            let host = host_ip(&out, cli.host).await?;
            dlna::stop(&out, host, cli.renderer_url.as_deref()).await?;
        }
    }
    Ok(())
}

/// eISCP control address: the one given, or the first receiver found.
async fn resolve(out: &out::Out, host: Option<IpAddr>) -> Result<SocketAddr> {
    if let Some(ip) = host {
        return Ok(SocketAddr::new(ip, eiscp::DEFAULT_PORT));
    }
    out.line("No --host given: looking for the receiver...");
    let found = eiscp::discover(&[], Duration::from_secs(3)).await?;
    let dev = found
        .iter()
        .find(|d| d.model.contains("RZ50"))
        .or(found.first())
        .context("no eISCP device answered; give --host <IP>, or --broadcast in `discover`")?;
    out.line(&format!("Found {} at {}", dev.model, dev.control_addr()));
    Ok(dev.control_addr())
}

async fn host_ip(out: &out::Out, host: Option<IpAddr>) -> Result<IpAddr> {
    Ok(resolve(out, host).await?.ip())
}

async fn auto(out: &out::Out, host: Option<IpAddr>, no_scan: bool) -> Result<()> {
    let mut report = String::from("# TX-RZ50 reconnaissance report\n\n");
    report += &format!(
        "Run {} by rz50-recon {}.\n\n",
        out.started(),
        env!("CARGO_PKG_VERSION")
    );

    out.section("eISCP discovery");
    let devices = eiscp_cmds::discover(out, &[], Duration::from_secs(3)).await?;
    report += "## eISCP discovery\n\n";
    if devices.is_empty() {
        report += "No answer to the UDP broadcast.\n\n";
    }
    for d in &devices {
        report += &format!(
            "- `{}` at {} (model {}, port {}, region {}, id {})\n",
            d.raw,
            d.addr.ip(),
            d.model,
            d.port,
            d.region,
            d.identifier
        );
    }
    report += "\n";
    let addr = match host {
        Some(ip) => SocketAddr::new(ip, eiscp::DEFAULT_PORT),
        None => match devices
            .iter()
            .find(|d| d.model.contains("RZ50"))
            .or(devices.first())
        {
            Some(d) => d.control_addr(),
            None => bail!("no receiver found: run again with --host <IP>"),
        },
    };

    out.section("Simultaneous eISCP connections");
    report += "## Simultaneous eISCP connections\n\n";
    report += &eiscp_cmds::connections(out, addr, 6).await?;
    report += "\n";

    if !no_scan {
        out.section("QSTN scan");
        report += "## Commands that answer QSTN\n\n";
        report += &eiscp_cmds::scan(out, addr, &[], Duration::from_millis(1200)).await?;
        report += "\n";
    }

    out.section("SSDP / UPnP");
    report += "## UPnP / DLNA\n\n";
    report += &upnp::survey(out, Some(addr.ip()), Duration::from_secs(4)).await?;
    report += "\n";

    out.section("mDNS");
    report += "## mDNS services\n\n";
    report += &mdns::browse(out, Some(addr.ip()), Duration::from_secs(5)).await?;
    report += "\n";

    report += "## Still to do by hand\n\n\
        - `rz50-recon dlna-play <file.flac>` then with `--no-length`, and the same with a MP3 and a WAV.\n\
        - `rz50-recon dlna-live` then `--format l16`: press Enter at each beep to measure the latency.\n\
        - `rz50-recon monitor` while using the remote and the Onkyo app: what the receiver pushes.\n";
    let path = out.write("report.md", &report)?;
    out.line(&format!("\nReport written to {}", path.display()));
    Ok(())
}
