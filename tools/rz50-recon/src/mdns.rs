//! mDNS browse for the streaming services the receiver may advertise.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

use anyhow::Result;
use mdns_sd::{ServiceDaemon, ServiceEvent};

use crate::out::Out;

const TYPES: &[(&str, &str)] = &[
    ("_googlecast._tcp.local.", "Chromecast"),
    ("_raop._tcp.local.", "AirPlay audio (RAOP)"),
    ("_airplay._tcp.local.", "AirPlay"),
    ("_spotify-connect._tcp.local.", "Spotify Connect"),
    ("_sonos._tcp.local.", "Sonos"),
    ("_http._tcp.local.", "HTTP"),
];

pub async fn browse(out: &Out, host: Option<IpAddr>, wait: Duration) -> Result<String> {
    let daemon = ServiceDaemon::new()?;
    let receivers: Vec<_> = TYPES
        .iter()
        .map(|(ty, label)| Ok((*label, daemon.browse(ty)?)))
        .collect::<Result<_>>()?;
    let deadline = std::time::Instant::now() + wait;
    // label -> (instance name -> description)
    let mut found: BTreeMap<&str, BTreeMap<String, String>> = BTreeMap::new();
    while std::time::Instant::now() < deadline {
        for (label, rx) in &receivers {
            while let Ok(ev) = rx.try_recv() {
                if let ServiceEvent::ServiceResolved(info) = ev {
                    let addrs: Vec<IpAddr> = info
                        .get_addresses()
                        .iter()
                        .map(|a| a.to_ip_addr())
                        .collect();
                    if host.is_some_and(|h| !addrs.contains(&h)) {
                        continue;
                    }
                    let txt: Vec<String> = info
                        .get_properties()
                        .iter()
                        .map(|p| format!("{}={}", p.key(), p.val_str()))
                        .collect();
                    let desc = format!(
                        "{} port {} on {:?}; TXT: {}",
                        info.get_hostname(),
                        info.get_port(),
                        addrs,
                        txt.join(" ")
                    );
                    found
                        .entry(label)
                        .or_default()
                        .insert(info.get_fullname().to_owned(), desc);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = daemon.shutdown();

    let mut md = String::new();
    for (_, label) in TYPES {
        match found.get(label) {
            Some(items) => {
                for (name, desc) in items {
                    let line = format!("- {label}: `{name}`: {desc}");
                    out.line(&line);
                    md += &line;
                    md += "\n";
                }
            }
            None => {
                let line = format!("- {label}: not seen");
                out.line(&line);
                md += &line;
                md += "\n";
            }
        }
    }
    Ok(md)
}
