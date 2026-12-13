//! The driver against the simulated receiver.

use std::time::Duration;

use amp::{AmpHandle, BandKind, Command, Direction, Link, Zone};
use onkyo::Config;
use onkyo::sim::SimReceiver;

const WAIT: Duration = Duration::from_secs(3);

async fn setup() -> (SimReceiver, AmpHandle) {
    let sim = SimReceiver::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let mut cfg = Config::new(sim.addr());
    cfg.keepalive = Duration::from_millis(300);
    cfg.reply_timeout = Duration::from_millis(300);
    let amp = onkyo::spawn(cfg);
    amp.wait_for(WAIT, |s| {
        s.link == Link::Connected
            && s.caps.inputs.len() == 14
            && s.main().volume.is_some()
            && s.listening_mode.is_some()
    })
    .await
    .expect("connected with the receiver's description");
    (sim, amp)
}

#[tokio::test]
async fn reads_capabilities_and_state() {
    let (_sim, amp) = setup().await;
    let s = amp.snapshot();
    assert_eq!(s.caps.model, "TX-RZ50");
    assert_eq!(s.main().volume, Some(40));
    assert_eq!(s.input_name(Zone::MAIN).as_deref(), Some("NET"));
    assert_eq!(s.listening_mode_name().as_deref(), Some("Stereo"));
    let tuner = s.caps.tuner.unwrap();
    assert!(
        tuner
            .presets
            .iter()
            .any(|p| p.name == "RADIO D" && p.band == BandKind::Dab)
    );
}

#[tokio::test]
async fn volume_mute_input_and_modes() {
    let (sim, amp) = setup().await;
    amp.send(Command::SetVolume {
        zone: Zone::MAIN,
        level: 30,
    })
    .unwrap();
    amp.send(Command::StepVolume {
        zone: Zone::MAIN,
        direction: Direction::Up,
    })
    .unwrap();
    amp.send(Command::Mute {
        zone: Zone::MAIN,
        on: None,
    })
    .unwrap();
    amp.send(Command::SelectInput {
        zone: Zone::MAIN,
        input_id: "05".into(),
    })
    .unwrap();
    amp.send(Command::CycleListeningMode {
        group_id: "MUSIC".into(),
    })
    .unwrap();
    let s = amp
        .wait_for(WAIT, |s| {
            s.main().volume == Some(31)
                && s.main().muted == Some(true)
                && s.main().input_id.as_deref() == Some("05")
                && s.listening_mode.as_deref() == Some("0C")
        })
        .await
        .expect("state follows the commands");
    assert_eq!(s.input_name(Zone::MAIN).as_deref(), Some("PC"));
    assert_eq!(sim.state().volume[0], 31);
}

#[tokio::test]
async fn tuner_and_presets() {
    let (sim, amp) = setup().await;
    amp.send(Command::Tune { freq_khz: 105_100 }).unwrap();
    amp.wait_for(WAIT, |s| {
        s.main().input_id.as_deref() == Some("24") && s.tuner.freq_khz == Some(105_100)
    })
    .await
    .expect("switched to FM and tuned");
    amp.send(Command::StepTuning {
        direction: Direction::Up,
    })
    .unwrap();
    amp.wait_for(WAIT, |s| s.tuner.freq_khz == Some(105_150))
        .await
        .expect("stepped up 50 kHz");
    amp.send(Command::SelectPreset { number: 3 }).unwrap();
    let s = amp
        .wait_for(WAIT, |s| {
            s.tuner.preset == Some(3) && s.tuner.freq_khz == Some(93_300)
        })
        .await
        .expect("preset recalled");
    assert_eq!(sim.state().freq_khz, 93_300);
    assert_eq!(s.tuner.preset, Some(3));
}

#[tokio::test]
async fn evicted_then_taken_back_on_command() {
    let (sim, amp) = setup().await;
    // Another application connects: the receiver stops answering the driver.
    let mut other = eiscp::Connection::connect(sim.addr(), WAIT).await.unwrap();
    amp.wait_for(WAIT, |s| s.link == Link::Evicted)
        .await
        .expect("eviction noticed");

    // The other application changes the volume; the driver does not see it.
    other.send(&eiscp::Message::new("MVL", "14")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(amp.snapshot().main().volume, Some(40));

    // A command takes the connection back, refreshes the state, then runs.
    amp.send(Command::StepVolume {
        zone: Zone::MAIN,
        direction: Direction::Down,
    })
    .unwrap();
    amp.wait_for(WAIT, |s| {
        s.link == Link::Connected && s.main().volume == Some(19)
    })
    .await
    .expect("reconnected, refreshed and executed");
}

#[tokio::test]
async fn a_receiver_that_never_answers_is_not_an_eviction() {
    // Accepts connections and reads them, but never answers (a stuck network module).
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((sock, _)) = listener.accept().await {
            held.push(sock);
        }
    });
    let mut cfg = Config::new(addr);
    cfg.keepalive = Duration::from_millis(200);
    cfg.reply_timeout = Duration::from_millis(200);
    cfg.max_backoff = Duration::from_millis(200);
    let amp = onkyo::spawn(cfg);
    amp.wait_for(WAIT, |s| s.link == Link::NoAnswer)
        .await
        .expect("silence noticed");
    // It keeps trying on its own (no command needed), and never calls it an eviction.
    let mut seen = std::collections::HashSet::new();
    for _ in 0..40 {
        seen.insert(format!("{:?}", amp.snapshot().link));
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        seen.contains("Connecting") || seen.contains("Connected"),
        "{seen:?}"
    );
    assert!(!seen.contains("Evicted"), "{seen:?}");
}

#[tokio::test]
async fn stops_reconnecting_when_the_receiver_keeps_closing() {
    // Answers, then closes each connection shortly after (as when another client keeps
    // taking the receiver). The driver must not reconnect without end.
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = std::sync::Arc::new(AtomicU32::new(0));
    let count = accepted.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let _ = sock
                    .write_all(&eiscp::Message::new("PWR", "00").encode())
                    .await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            });
        }
    });
    let mut cfg = Config::new(addr);
    cfg.max_backoff = Duration::from_millis(100);
    let amp = onkyo::spawn(cfg);
    amp.wait_for(Duration::from_secs(10), |s| s.link == Link::Evicted)
        .await
        .expect("gave up after a few short sessions");
    let n = accepted.load(Ordering::SeqCst);
    assert!(n <= 4, "{n} connections");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        n,
        "no more attempts on its own"
    );

    // A command from the user tries again.
    amp.send(Command::Reconnect).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(accepted.load(Ordering::SeqCst) > n);
}

#[tokio::test]
async fn reconnects_after_the_receiver_restarts() {
    // Nothing listens yet: the driver keeps retrying.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);
    let mut cfg = Config::new(addr);
    cfg.max_backoff = Duration::from_millis(200);
    let amp = onkyo::spawn(cfg);
    amp.wait_for(WAIT, |s| matches!(s.link, Link::Lost(_)))
        .await
        .expect("connection refused");
    amp.send(Command::SetVolume {
        zone: Zone::MAIN,
        level: 20,
    })
    .unwrap();

    let _sim = SimReceiver::start(addr).await.unwrap();
    amp.wait_for(Duration::from_secs(5), |s| {
        s.link == Link::Connected && s.main().volume == Some(20)
    })
    .await
    .expect("connected and ran the queued command");
}

#[tokio::test]
async fn tone_controls_follow_the_listening_mode() {
    let (sim, amp) = setup().await;
    amp.wait_for(WAIT, |s| {
        s.tone.bass == Some(5) && s.tone.available == Some(true)
    })
    .await
    .expect("tone read at connection");
    amp.send(Command::SetTone {
        bass: Some(-3),
        treble: Some(2),
    })
    .unwrap();
    amp.wait_for(WAIT, |s| {
        s.tone.bass == Some(-3) && s.tone.treble == Some(2)
    })
    .await
    .expect("tone set");
    assert_eq!((sim.state().bass, sim.state().treble), (-3, 2));

    // Direct bypasses the tone controls; the driver asks again after the mode change.
    amp.send(Command::SetListeningMode {
        mode_id: "01".into(),
    })
    .unwrap();
    amp.wait_for(WAIT, |s| s.tone.available == Some(false))
        .await
        .expect("tone unavailable in Direct");
    amp.send(Command::SetListeningMode {
        mode_id: "00".into(),
    })
    .unwrap();
    amp.wait_for(WAIT, |s| s.tone.available == Some(true))
        .await
        .expect("tone back in Stereo");
}

#[tokio::test]
async fn store_preset() {
    let (sim, amp) = setup().await;
    amp.send(Command::Tune { freq_khz: 101_100 }).unwrap();
    amp.wait_for(WAIT, |s| s.tuner.freq_khz == Some(101_100))
        .await
        .expect("tuned");
    amp.send(Command::StorePreset { number: 7 }).unwrap();
    amp.wait_for(WAIT, |s| s.tuner.preset == Some(7))
        .await
        .expect("stored in slot 7");
    assert!(sim.state().fm_presets.contains(&(7, 101_100)));
}

#[tokio::test]
async fn dab_steps_through_the_services() {
    let (sim, amp) = setup().await;
    amp.send(Command::SelectInput {
        zone: Zone::MAIN,
        input_id: "33".into(),
    })
    .unwrap();
    amp.wait_for(WAIT, |s| s.main().input_id.as_deref() == Some("33"))
        .await
        .expect("on DAB");
    amp.send(Command::StepTuning {
        direction: Direction::Up,
    })
    .unwrap();
    amp.wait_for(WAIT, |s| s.tuner.station.as_deref() == Some("HOT"))
        .await
        .expect("next DAB service");
    assert_eq!(sim.state().dab_station, 1);
}

#[tokio::test]
async fn inputs_zones_and_the_incoming_signal() {
    let (sim, amp) = setup().await;
    // On NET the receiver describes no format.
    amp.wait_for(WAIT, |s| {
        s.audio.as_ref().is_some_and(|a| a.port == "NETWORK")
    })
    .await
    .expect("signal described at connection");
    // Another input: its sound and picture are asked again.
    amp.send(Command::SelectInput {
        zone: Zone::MAIN,
        input_id: "10".into(),
    })
    .unwrap();
    let s = amp
        .wait_for(WAIT, |s| {
            s.audio.as_ref().is_some_and(|a| a.format == "Dolby TrueHD")
                && s.video.as_ref().is_some_and(|v| v.port == "HDMI 1")
        })
        .await
        .expect("Blu-ray signal");
    assert_eq!(s.audio.unwrap().channel_count(), Some(8));
    // A mode the sound does not allow is refused; the mode stays.
    amp.send(Command::SetListeningMode {
        mode_id: "82".into(),
    })
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sim.state().listening_mode, "00");
    // Zone 2: power, its own input and volume.
    amp.send(Command::Power {
        zone: Zone(2),
        on: true,
    })
    .unwrap();
    amp.send(Command::SelectInput {
        zone: Zone(2),
        input_id: "23".into(),
    })
    .unwrap();
    amp.send(Command::SetVolume {
        zone: Zone(2),
        level: 50,
    })
    .unwrap();
    let s = amp
        .wait_for(WAIT, |s| {
            s.zone(Zone(2)).is_some_and(|z| {
                z.power == Some(true) && z.input_id.as_deref() == Some("23") && z.volume == Some(50)
            })
        })
        .await
        .expect("zone 2 follows");
    assert_eq!(
        s.main().input_id.as_deref(),
        Some("10"),
        "main zone untouched"
    );
    assert!(sim.state().power[1]);
    // Above the zone's maximum: refused before sending.
    assert!(
        amp.send(Command::SetVolume {
            zone: Zone(2),
            level: 200,
        })
        .is_ok()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sim.state().volume[1], 50);
}

#[tokio::test]
async fn settings_read_changed_and_refused() {
    let (sim, amp) = setup().await;
    amp.wait_for(WAIT, |s| {
        s.settings.get("DIM").map(String::as_str) == Some("00")
            && s.settings.get("NSB").map(String::as_str) == Some("ON")
    })
    .await
    .expect("settings read at connection");
    let set = |code: &str, value: &str| {
        amp.send(Command::SetSetting {
            code: code.into(),
            value: value.into(),
        })
        .unwrap()
    };
    set("DIM", "02");
    set("AVS", "UP");
    amp.wait_for(WAIT, |s| {
        s.settings.get("DIM").map(String::as_str) == Some("02")
            && s.settings.get("AVS").map(String::as_str) == Some("+005")
    })
    .await
    .expect("changes shown");
    // Levels cannot change in Stereo: the value stays.
    set("SWL", "UP");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sim.state().settings["SWL"], "000");
    assert_eq!(amp.snapshot().settings["SWL"], "000");
}
