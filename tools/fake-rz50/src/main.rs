//! Simulated TX-RZ50: `fake-rz50`, then `rz50 --host 127.0.0.1 status`.

use std::net::{IpAddr, SocketAddr};

use clap::Parser;
use onkyo::sim::SimReceiver;

#[derive(Parser)]
#[command(name = "fake-rz50", version, about = "Simulated TX-RZ50 (eISCP)")]
struct Cli {
    /// Address to listen on.
    #[arg(long, default_value = "127.0.0.1")]
    bind: IpAddr,
    #[arg(long, default_value_t = 60128)]
    port: u16,
    /// Do not print the traffic.
    #[arg(long)]
    quiet: bool,
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let cli = Cli::parse();
    let sim = SimReceiver::start(SocketAddr::new(cli.bind, cli.port)).await?;
    println!(
        "Simulated TX-RZ50 listening on {} (Ctrl+C to stop)",
        sim.addr()
    );
    let mut log = sim.log();
    loop {
        tokio::select! {
            line = log.recv() => {
                if let Ok(line) = line
                    && !cli.quiet {
                        let short: String = line.chars().take(160).collect();
                        println!("{short}");
                    }
            }
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}
