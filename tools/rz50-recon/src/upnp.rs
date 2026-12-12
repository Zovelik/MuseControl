//! SSDP discovery, UPnP device descriptions and SOAP calls.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::Url;
use tokio::net::UdpSocket;

use crate::out::Out;

const SSDP_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);
pub const AVTRANSPORT: &str = "urn:schemas-upnp-org:service:AVTransport:1";
pub const CONNECTION_MANAGER: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";

#[derive(Debug, Clone)]
pub struct SsdpReply {
    pub from: IpAddr,
    pub location: String,
    pub st: String,
    pub usn: String,
    pub server: String,
}

/// `local` is the interface to search on: Windows sends multicast through one interface
/// only, which may be a virtual adapter (VirtualBox, Hyper-V, VPN) instead of the LAN.
/// With `unicast`, the search also goes straight to that host (UPnP 1.1 unicast M-SEARCH).
pub async fn ssdp_search(
    local: Option<IpAddr>,
    unicast: Option<IpAddr>,
    targets: &[&str],
    wait: Duration,
) -> Result<Vec<SsdpReply>> {
    let bind_ip = local.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let sock = UdpSocket::bind(SocketAddr::new(bind_ip, 0)).await?;
    if let Some(IpAddr::V4(v4)) = local {
        let s = socket2::SockRef::from(&sock);
        s.set_multicast_if_v4(&v4)?;
    }
    sock.set_multicast_ttl_v4(4)?;
    for st in targets {
        let req = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {st}\r\nUSER-AGENT: rz50-recon/0 UPnP/1.1\r\n\r\n"
        );
        for _ in 0..2 {
            sock.send_to(req.as_bytes(), SSDP_ADDR).await?;
        }
        if let Some(h) = unicast {
            let req = req.replace("239.255.255.250:1900", &format!("{h}:1900"));
            let _ = sock.send_to(req.as_bytes(), SocketAddr::new(h, 1900)).await;
        }
    }
    let mut replies: Vec<SsdpReply> = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 4096];
    while let Ok(Ok((n, from))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        let text = String::from_utf8_lossy(&buf[..n]);
        let mut h = BTreeMap::new();
        for line in text.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                h.insert(k.trim().to_ascii_uppercase(), v.trim().to_owned());
            }
        }
        let r = SsdpReply {
            from: from.ip(),
            location: h.remove("LOCATION").unwrap_or_default(),
            st: h.remove("ST").unwrap_or_default(),
            usn: h.remove("USN").unwrap_or_default(),
            server: h.remove("SERVER").unwrap_or_default(),
        };
        if !replies.iter().any(|x| x.usn == r.usn && x.st == r.st) {
            replies.push(r);
        }
    }
    Ok(replies)
}

#[derive(Debug, Clone)]
pub struct Service {
    pub service_type: String,
    pub control_url: Url,
    pub scpd_url: Option<Url>,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub location: Url,
    pub friendly_name: String,
    pub manufacturer: String,
    pub model_name: String,
    pub model_number: String,
    pub device_types: Vec<String>,
    pub services: Vec<Service>,
    pub raw_xml: String,
}

impl Device {
    pub fn service(&self, prefix: &str) -> Option<&Service> {
        let base = prefix.trim_end_matches(":1");
        self.services
            .iter()
            .find(|s| s.service_type.starts_with(base))
    }
}

pub fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("rz50-recon/0 UPnP/1.1")
        .build()
        .expect("HTTP client")
}

pub async fn fetch_device(location: &str) -> Result<Device> {
    let location = Url::parse(location)?;
    let xml = http()
        .get(location.clone())
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let doc = roxmltree::Document::parse(&xml).context("device description is not valid XML")?;
    let text = |n: roxmltree::Node, tag: &str| {
        n.descendants()
            .find(|c| c.tag_name().name() == tag)
            .and_then(|c| c.text())
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let root = doc.root_element();
    let base = match text(root, "URLBase") {
        b if b.is_empty() => location.clone(),
        b => Url::parse(&b).unwrap_or(location.clone()),
    };
    let device_node = root
        .descendants()
        .find(|n| n.tag_name().name() == "device")
        .ok_or_else(|| anyhow!("no <device> in the description"))?;
    let mut services = Vec::new();
    for s in root
        .descendants()
        .filter(|n| n.tag_name().name() == "service")
    {
        let control = text(s, "controlURL");
        let Ok(control_url) = base.join(&control) else {
            continue;
        };
        services.push(Service {
            service_type: text(s, "serviceType"),
            control_url,
            scpd_url: base.join(&text(s, "SCPDURL")).ok(),
        });
    }
    Ok(Device {
        location,
        friendly_name: text(device_node, "friendlyName"),
        manufacturer: text(device_node, "manufacturer"),
        model_name: text(device_node, "modelName"),
        model_number: text(device_node, "modelNumber"),
        device_types: root
            .descendants()
            .filter(|n| n.tag_name().name() == "deviceType")
            .filter_map(|n| n.text().map(|t| t.trim().to_owned()))
            .collect(),
        services,
        raw_xml: xml,
    })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Calls a UPnP action; returns the output arguments, or the UPnP fault as an error.
pub async fn soap(
    service: &Service,
    action: &str,
    args: &[(&str, &str)],
) -> Result<BTreeMap<String, String>> {
    let mut body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><u:{action} xmlns:u=\"{}\">",
        service.service_type
    );
    for (k, v) in args {
        body += &format!("<{k}>{}</{k}>", xml_escape(v));
    }
    body += &format!("</u:{action}></s:Body></s:Envelope>");
    let resp = http()
        .post(service.control_url.clone())
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header(
            "SOAPAction",
            format!("\"{}#{action}\"", service.service_type),
        )
        .body(body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        let fault = roxmltree::Document::parse(&text)
            .ok()
            .map(|d| {
                let get = |t: &str| {
                    d.descendants()
                        .find(|n| n.tag_name().name() == t)
                        .and_then(|n| n.text())
                        .unwrap_or("")
                        .to_owned()
                };
                format!(
                    "UPnP error {} {}",
                    get("errorCode"),
                    get("errorDescription")
                )
            })
            .unwrap_or_else(|| text.chars().take(300).collect());
        bail!("{action} failed ({status}): {fault}");
    }
    let doc = roxmltree::Document::parse(&text)?;
    let mut outv = BTreeMap::new();
    let wanted = format!("{action}Response");
    if let Some(r) = doc.descendants().find(|n| n.tag_name().name() == wanted) {
        for c in r.children().filter(|c| c.is_element()) {
            outv.insert(
                c.tag_name().name().to_owned(),
                c.text().unwrap_or_default().to_owned(),
            );
        }
    }
    Ok(outv)
}

/// Finds the MediaRenderer of the receiver at `host` (or the first one when `host` is None).
pub async fn find_renderer(host: Option<IpAddr>, wait: Duration) -> Result<Device> {
    let local = host.and_then(|h| crate::http_serve::local_ip_towards(h).ok());
    let replies = ssdp_search(
        local,
        host,
        &["urn:schemas-upnp-org:device:MediaRenderer:1"],
        wait,
    )
    .await?;
    let mut locations: Vec<&str> = replies
        .iter()
        .filter(|r| host.is_none_or(|h| r.from == h))
        .map(|r| r.location.as_str())
        .collect();
    locations.dedup();
    for loc in locations {
        if let Ok(d) = fetch_device(loc).await
            && d.service(AVTRANSPORT).is_some()
        {
            return Ok(d);
        }
    }
    bail!(
        "no DLNA MediaRenderer answered{}",
        host.map(|h| format!(" at {h}")).unwrap_or_default()
    )
}

/// Lists everything that answers SSDP; details the devices of the receiver.
pub async fn survey(out: &Out, host: Option<IpAddr>, wait: Duration) -> Result<String> {
    let local = host.and_then(|h| crate::http_serve::local_ip_towards(h).ok());
    if let Some(l) = local {
        out.line(&format!("SSDP search from {l}"));
    }
    let replies = ssdp_search(
        local,
        host,
        &["ssdp:all", "urn:schemas-upnp-org:device:MediaRenderer:1"],
        wait,
    )
    .await?;
    let mut md = String::new();
    let mine: Vec<&SsdpReply> = replies
        .iter()
        .filter(|r| host.is_none_or(|h| r.from == h))
        .collect();
    out.line(&format!(
        "{} SSDP answers, {} from the receiver",
        replies.len(),
        mine.len()
    ));
    if mine.is_empty() {
        md += "The receiver does not answer SSDP: no DLNA renderer seen.\n";
        return Ok(md);
    }
    let mut locations: Vec<String> = mine.iter().map(|r| r.location.clone()).collect();
    locations.sort();
    locations.dedup();
    md += &format!("SERVER header: `{}`\n\n", mine[0].server);
    let sts: BTreeSet<&str> = mine.iter().map(|r| r.st.as_str()).collect();
    md += &format!(
        "Advertised types: {}\n\n",
        sts.into_iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );

    for (i, loc) in locations.iter().enumerate() {
        out.line(&format!("Description: {loc}"));
        let dev = match fetch_device(loc).await {
            Ok(d) => d,
            Err(e) => {
                md += &format!("- {loc}: {e}\n");
                continue;
            }
        };
        out.write(&format!("upnp-device-{i}.xml"), &dev.raw_xml)?;
        md += &format!(
            "### {} ({} {} {})\n\nDescription `{}` (saved as upnp-device-{i}.xml). Device types: {}.\n\nServices:\n\n",
            dev.friendly_name,
            dev.manufacturer,
            dev.model_name,
            dev.model_number,
            dev.location,
            dev.device_types.join(", ")
        );
        for s in &dev.services {
            md += &format!("- `{}` at `{}`\n", s.service_type, s.control_url);
            if let Some(scpd) = &s.scpd_url
                && let Ok(r) = http().get(scpd.clone()).send().await
                && let Ok(t) = r.text().await
            {
                let short = s.service_type.rsplit(':').nth(1).unwrap_or("svc");
                out.write(&format!("upnp-device-{i}-{short}.xml"), &t)?;
            }
        }
        md += "\n";
        if let Some(cm) = dev.service(CONNECTION_MANAGER) {
            match soap(cm, "GetProtocolInfo", &[]).await {
                Ok(info) => {
                    let sink = info.get("Sink").cloned().unwrap_or_default();
                    out.write(
                        &format!("upnp-device-{i}-sink-protocols.txt"),
                        &sink.replace(',', "\n"),
                    )?;
                    md += &summarize_sink(&sink);
                    out.line(&summarize_sink(&sink));
                }
                Err(e) => md += &format!("GetProtocolInfo: {e}\n\n"),
            }
        }
    }
    Ok(md)
}

use std::collections::BTreeSet;

fn summarize_sink(sink: &str) -> String {
    let mimes: BTreeSet<String> = sink
        .split(',')
        .filter_map(|p| p.split(':').nth(2).map(|m| m.trim().to_lowercase()))
        .filter(|m| !m.is_empty())
        .collect();
    let has = |needles: &[&str]| {
        mimes
            .iter()
            .any(|m| needles.iter().any(|n| m.starts_with(n)))
    };
    let mut s = format!(
        "Renderer accepts {} formats (full list in the sink-protocols file):\n\n",
        mimes.len()
    );
    for (label, needles) in [
        ("FLAC", &["audio/flac", "audio/x-flac"][..]),
        ("MP3", &["audio/mpeg", "audio/mp3"][..]),
        ("WAV", &["audio/wav", "audio/x-wav", "audio/wave"][..]),
        ("L16 (raw PCM)", &["audio/l16"][..]),
        (
            "AAC",
            &[
                "audio/mp4",
                "audio/aac",
                "audio/x-m4a",
                "audio/vnd.dlna.adts",
            ][..],
        ),
        (
            "DSD",
            &["audio/dsd", "audio/x-dsd", "audio/x-dsf", "audio/x-dff"][..],
        ),
    ] {
        s += &format!("- {label}: {}\n", if has(needles) { "yes" } else { "no" });
    }
    s += &format!(
        "\nAll MIME types: {}\n\n",
        mimes.into_iter().collect::<Vec<_>>().join(", ")
    );
    s
}
