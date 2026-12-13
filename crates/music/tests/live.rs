//! The computer's sound through the player, against a tiny fake renderer.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use music::player::{self, LiveSource, PlayerCommand, PlayerConfig, Status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct Quiet;

impl dlna::PcmSource for Quiet {
    fn rate(&self) -> u32 {
        44_100
    }
    fn take(&self, _: usize, _: &mut Vec<i16>) {}
    fn reset(&self) {}
}

const DESCRIPTION: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><device>
<friendlyName>Fake</friendlyName><modelName>Fake</modelName>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
<controlURL>/ctrl</controlURL></service></serviceList></device></root>"#;

/// Answers the description and every SOAP action; records the actions with their body.
async fn fake_renderer() -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if body.len() < len {
                        continue;
                    }
                    let reply = if head.starts_with("GET") {
                        DESCRIPTION.to_owned()
                    } else {
                        let action = head
                            .lines()
                            .find_map(|l| l.split_once('#').map(|(_, a)| a.trim_matches('"')))
                            .unwrap_or_default()
                            .to_owned();
                        log.lock().unwrap().push((action.clone(), body.to_owned()));
                        let out = match action.as_str() {
                            "GetTransportInfo" => {
                                "<CurrentTransportState>PLAYING</CurrentTransportState>"
                            }
                            "GetPositionInfo" => {
                                "<TrackURI>http://x/f/1.mp3</TrackURI><RelTime>0:00:42</RelTime><TrackDuration>0:03:00</TrackDuration>"
                            }
                            _ => "",
                        };
                        format!(
                            "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
<u:{action}Response xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">{out}</u:{action}Response></s:Body></s:Envelope>"
                        )
                    };
                    let _ = s
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                                reply.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                    return;
                }
            });
        }
    });
    (format!("http://{addr}/desc.xml"), seen)
}

async fn wait(
    state: &mut tokio::sync::watch::Receiver<player::PlayerState>,
    f: impl Fn(&player::PlayerState) -> bool,
) -> player::PlayerState {
    let ok = tokio::time::timeout(Duration::from_secs(5), state.wait_for(|s| f(s)))
        .await
        .is_ok();
    let now = state.borrow().clone();
    assert!(ok, "not in time; state {now:?}");
    now
}

#[tokio::test]
async fn plays_the_computer_sound_then_stops_it() {
    let (location, seen) = fake_renderer().await;
    let host: IpAddr = "127.0.0.1".parse().unwrap();
    let p = player::spawn(PlayerConfig {
        host,
        renderer: Some(location),
    });
    let mut state = p.state();
    p.send(PlayerCommand::Live(LiveSource(Arc::new(Quiet))));
    let st = wait(&mut state, |s| s.live && s.status == Status::Playing).await;
    assert!(st.error.is_none(), "{:?}", st.error);

    let set = seen
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| a == "SetAVTransportURI")
        .map(|(_, b)| b.clone())
        .expect("a stream was set");
    assert!(set.contains("/live/1.pcm"), "{set}");
    assert!(
        set.contains("audio/L16;rate=44100;channels=2:DLNA.ORG_OP=00"),
        "{set}"
    );
    assert!(set.contains("audioBroadcast"));
    // The stream is served while it plays.
    let url = set
        .split("<CurrentURI>")
        .nth(1)
        .and_then(|r| r.split('<').next())
        .unwrap()
        .to_owned();
    let client = reqwest::Client::new();
    assert_eq!(client.head(&url).send().await.unwrap().status(), 200);

    // The play/pause button stops it; the stream is gone.
    p.send(PlayerCommand::TogglePause);
    wait(&mut state, |s| !s.live).await;
    assert!(seen.lock().unwrap().iter().any(|(a, _)| a == "Stop"));
    assert_eq!(client.head(&url).send().await.unwrap().status(), 404);
}
