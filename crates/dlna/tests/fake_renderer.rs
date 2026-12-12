//! The file server, and the renderer control against a tiny fake renderer.

use std::sync::{Arc, Mutex};

use dlna::{FileServer, Renderer, TrackMeta, TransportState};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn serves_files_with_ranges() {
    let dir = std::env::temp_dir().join(format!("dlna-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("song.mp3");
    std::fs::write(&path, b"0123456789").unwrap();

    let server = FileServer::start("127.0.0.1".parse().unwrap())
        .await
        .unwrap();
    let url = server.serve(&path).unwrap();
    assert_eq!(server.serve(&path).unwrap(), url, "same file, same address");
    assert!(server.serve(&dir.join("notes.txt")).is_none());

    let client = reqwest::Client::new();
    let head = client.head(&url).send().await.unwrap();
    assert_eq!(head.status(), 200);
    assert_eq!(head.headers()["content-type"], "audio/mpeg");
    assert_eq!(head.headers()["content-length"], "10");
    assert!(head.headers().contains_key("contentfeatures.dlna.org"));

    let body = client
        .get(&url)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(&body[..], b"0123456789");
    let part = client
        .get(&url)
        .header("Range", "bytes=4-")
        .send()
        .await
        .unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(&part.bytes().await.unwrap()[..], b"456789");

    let missing = url.replace("/f/1.", "/f/99.");
    assert_eq!(client.get(&missing).send().await.unwrap().status(), 404);
    let _ = std::fs::remove_dir_all(&dir);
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

#[tokio::test]
async fn controls_a_renderer() {
    let (location, seen) = fake_renderer().await;
    let r = Renderer::open(&location).await.unwrap();
    assert_eq!(r.device.friendly_name, "Fake");
    let track = TrackMeta {
        title: "Titre".into(),
        artist: Some("Artiste".into()),
        url: "http://127.0.0.1:1/f/1.mp3".into(),
        mime: "audio/mpeg".into(),
        ..TrackMeta::default()
    };
    r.set_track(&track).await.unwrap();
    r.set_next(None).await.unwrap();
    r.play().await.unwrap();
    r.seek(61.0).await.unwrap();
    assert_eq!(r.transport_state().await.unwrap(), TransportState::Playing);
    let p = r.position().await.unwrap();
    assert_eq!((p.position_s, p.duration_s), (Some(42.0), Some(180.0)));

    let seen = seen.lock().unwrap();
    let actions: Vec<&str> = seen.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        actions,
        [
            "SetAVTransportURI",
            "SetNextAVTransportURI",
            "Play",
            "Seek",
            "GetTransportInfo",
            "GetPositionInfo"
        ]
    );
    // The DIDL goes escaped inside the SOAP argument.
    assert!(seen[0].1.contains("&lt;dc:title&gt;Titre&lt;/dc:title&gt;"));
    assert!(seen[3].1.contains("<Target>0:01:01</Target>"));
}
