//! eISCP tests: discovery, monitor, raw commands, QSTN scan, simultaneous connections.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::Result;
use eiscp::{Connection, DiscoveredDevice, Incoming, Message};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::out::Out;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Commands that answer QSTN in the 2014 Onkyo documents (from eiscp-commands.yaml):
/// zone, code, name, description.
const CATALOGUE: &str = include_str!("../data/qstn-commands.tsv");

pub async fn discover(
    out: &Out,
    broadcast: &[Ipv4Addr],
    wait: Duration,
) -> Result<Vec<DiscoveredDevice>> {
    let found = eiscp::discover(broadcast, wait).await?;
    if found.is_empty() {
        out.line("No eISCP device answered. Is the PC on the receiver's network? Try --broadcast <subnet>.255");
    }
    for d in &found {
        out.line(&format!(
            "{}  model={} port={} region={} id={}  ({})",
            d.addr.ip(),
            d.model,
            d.port,
            d.region,
            d.identifier,
            d.raw
        ));
    }
    Ok(found)
}

pub async fn monitor(out: &Out, addr: SocketAddr) -> Result<()> {
    let mut conn = Connection::connect(addr, CONNECT_TIMEOUT).await?;
    out.line(&format!(
        "Connected to {addr}. Type a command (e.g. PWRQSTN, MVLUP) and Enter; Ctrl+C to quit."
    ));
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    loop {
        tokio::select! {
            ev = conn.recv() => match ev {
                Some(Incoming::Message(m)) => out.line(&format!("{} <- {}", Out::now(), m)),
                Some(Incoming::BadFrame(e)) => out.line(&format!("{} !! {e}", Out::now())),
                Some(Incoming::Closed(e)) => {
                    out.line(&format!("{} connection closed {}", Out::now(), e.map(|e| e.to_string()).unwrap_or_default()));
                    return Ok(());
                }
                None => {
                    out.line(&format!("{} connection closed", Out::now()));
                    return Ok(());
                }
            },
            line = stdin.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let line = line.trim();
                if line.is_empty() { continue }
                match Message::parse_compact(line) {
                    Ok(m) => {
                        out.line(&format!("{} -> {}", Out::now(), m));
                        conn.send(&m).await?;
                    }
                    Err(e) => out.line(&format!("{e}")),
                }
            }
        }
    }
}

pub async fn send(out: &Out, addr: SocketAddr, commands: &[String], wait: Duration) -> Result<()> {
    let mut conn = Connection::connect(addr, CONNECT_TIMEOUT).await?;
    for c in commands {
        let m = Message::parse_compact(c)?;
        out.line(&format!("{} -> {}", Out::now(), m));
        conn.send(&m).await?;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, conn.recv()).await {
        match ev {
            Incoming::Message(m) => out.line(&format!("{} <- {}", Out::now(), m)),
            Incoming::BadFrame(e) => out.line(&format!("{} !! {e}", Out::now())),
            Incoming::Closed(_) => break,
        }
    }
    Ok(())
}

struct ScanRow {
    zone: String,
    code: String,
    name: String,
    answer: String,
}

/// Returns a Markdown summary; the full results go to scan.tsv and scan.md.
pub async fn scan(
    out: &Out,
    addr: SocketAddr,
    extra: &[String],
    timeout: Duration,
) -> Result<String> {
    let mut seen = BTreeSet::new();
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for line in CATALOGUE.lines().filter(|l| !l.trim().is_empty()) {
        let mut f = line.split('\t');
        let (zone, code, name) = (
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
        );
        if seen.insert(code.to_owned()) {
            entries.push((zone.into(), code.into(), name.into()));
        }
    }
    for e in extra {
        let code = e.trim().to_uppercase();
        if code.len() == 3 && seen.insert(code.clone()) {
            entries.push(("extra".into(), code, String::new()));
        }
    }

    let mut conn = Connection::connect(addr, CONNECT_TIMEOUT).await?;
    let mut pushed = Vec::new();
    if let Some(p) = conn.query("PWR", timeout, &mut pushed).await?
        && p.param != "01"
    {
        out.line(
            "Warning: the receiver is not on (PWR != 01); many commands answer N/A in standby.",
        );
    }
    out.line(&format!(
        "Querying {} commands, up to {} ms each...",
        entries.len(),
        timeout.as_millis()
    ));
    let started = Instant::now();
    let mut rows = Vec::new();
    for (i, (zone, code, name)) in entries.into_iter().enumerate() {
        let answer = match conn.query(&code, timeout, &mut pushed).await {
            Ok(Some(m)) => m.param,
            Ok(None) => "(no answer)".into(),
            Err(e) => {
                out.line(&format!("{code}: {e}; reconnecting"));
                tokio::time::sleep(Duration::from_secs(1)).await;
                conn = Connection::connect(addr, CONNECT_TIMEOUT).await?;
                "(connection lost)".into()
            }
        };
        out.log_only(&format!("{zone}\t{code}\t{answer}"));
        if (i + 1) % 20 == 0 {
            out.line(&format!(
                "  {} done, {:.0} s",
                i + 1,
                started.elapsed().as_secs_f32()
            ));
        }
        rows.push(ScanRow {
            zone,
            code,
            name,
            answer,
        });
        // Gentle pace: the receiver's command queue is small.
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    let is_na = |a: &str| a == "N/A";
    let is_silent = |a: &str| a.starts_with('(');
    let supported: Vec<&ScanRow> = rows
        .iter()
        .filter(|r| !is_na(&r.answer) && !is_silent(&r.answer))
        .collect();
    let na = rows.iter().filter(|r| is_na(&r.answer)).count();
    let silent = rows.iter().filter(|r| is_silent(&r.answer)).count();

    let mut tsv = String::from("zone\tcode\tname\tanswer\n");
    for r in &rows {
        tsv += &format!("{}\t{}\t{}\t{}\n", r.zone, r.code, r.name, r.answer);
    }
    tsv += "\n# Messages pushed during the scan\n";
    for m in &pushed {
        tsv += &format!("pushed\t{}\t\t{}\n", m.command, m.param);
    }
    out.write("scan.tsv", &tsv)?;
    // NRI carries the receiver's own description (inputs, presets, controls, zones).
    // Once on, the receiver gives it as the answer to NRIQSTN; in standby it only pushes it.
    let nri = rows
        .iter()
        .find(|r| r.code == "NRI" && r.answer.starts_with('<'))
        .map(|r| r.answer.as_str())
        .or_else(|| {
            pushed
                .iter()
                .rev()
                .find(|m| m.command == "NRI")
                .map(|m| m.param.as_str())
        });
    if let Some(nri) = nri {
        out.write("nri.xml", nri)?;
        out.line("Receiver information (NRI) saved to nri.xml");
    }

    let mut md = format!(
        "{} commands queried: {} answer with a value, {} answer N/A, {} stay silent. \
         Full list in `scan.tsv`.\n\n| Zone | Code | Name | Answer |\n|---|---|---|---|\n",
        rows.len(),
        supported.len(),
        na,
        silent
    );
    for r in &supported {
        let answer: String = r.answer.chars().take(60).collect();
        md += &format!(
            "| {} | {} | {} | `{}` |\n",
            r.zone,
            r.code,
            r.name,
            answer.replace('|', "\\|")
        );
    }
    out.write("scan.md", &md)?;
    out.line(&format!(
        "Scan done in {:.0} s: {} with a value, {} N/A, {} silent. See scan.md / scan.tsv.",
        started.elapsed().as_secs_f32(),
        supported.len(),
        na,
        silent
    ));
    Ok(md)
}

/// Opens connections one after another, keeping the earlier ones, and checks each still answers.
pub async fn connections(out: &Out, addr: SocketAddr, max: usize) -> Result<String> {
    let timeout = Duration::from_secs(2);
    let mut conns: Vec<Connection> = Vec::new();
    let mut summary = String::new();
    for n in 1..=max {
        match Connection::connect(addr, CONNECT_TIMEOUT).await {
            Ok(c) => conns.push(c),
            Err(e) => {
                let line = format!("Connection #{n} refused: {e}");
                out.line(&line);
                summary += &format!("- {line}\n");
                break;
            }
        }
        let mut alive = Vec::new();
        for (i, c) in conns.iter_mut().enumerate() {
            let mut others = Vec::new();
            let ok = matches!(c.query("PWR", timeout, &mut others).await, Ok(Some(_)));
            alive.push(if ok {
                format!("#{}", i + 1)
            } else {
                format!("#{} silent", i + 1)
            });
        }
        let line = format!("{n} open: {}", alive.join(", "));
        out.line(&line);
        summary += &format!("- {line}\n");
    }
    drop(conns);
    Ok(summary)
}
