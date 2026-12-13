//! The receiver's own description (NRI): model, zones, inputs, presets, tuner, mode keys.

use amp::{
    Band, BandKind, Capabilities, Input, InputKind, ModeFamily, ModeGroup, Preset, ToneCaps,
    TunerCaps, Zone, ZoneCaps,
};
use roxmltree::{Document, Node};

/// Input codes of the tuner bands.
pub const FM_INPUT: &str = "24";
pub const AM_INPUT: &str = "25";
pub const DAB_INPUT: &str = "33";

/// The kind of an input from its selector code, or its icon code (the receiver keeps
/// the icon of the original input when it is renamed).
pub fn input_kind(id: &str, icon: &str) -> InputKind {
    let of = |code: &str| match code.to_ascii_uppercase().as_str() {
        "10" => Some(InputKind::Disc),
        "02" => Some(InputKind::Game),
        "01" => Some(InputKind::Satellite),
        "11" => Some(InputKind::Streaming),
        "05" => Some(InputKind::Pc),
        "03" | "04" | "13" => Some(InputKind::Aux),
        "23" | "47" => Some(InputKind::Cd),
        "12" => Some(InputKind::Tv),
        "22" => Some(InputKind::Phono),
        "24" | "25" | "26" | "33" => Some(InputKind::Tuner),
        "2B" | "27" | "28" => Some(InputKind::Network),
        "2E" => Some(InputKind::Bluetooth),
        "29" | "2A" | "2C" => Some(InputKind::Usb),
        "80" => Some(InputKind::FollowMain),
        _ => None,
    };
    of(icon).or_else(|| of(id)).unwrap_or_default()
}

/// Fills `caps` from an NRI document, keeping its listening modes.
pub fn parse(xml: &str, caps: &mut Capabilities) -> Result<(), String> {
    let doc = Document::parse(xml).map_err(|e| format!("NRI is not valid XML: {e}"))?;
    let device = doc
        .descendants()
        .find(|n| n.has_tag_name("device"))
        .ok_or("NRI has no <device>")?;
    let text = |tag: &str| {
        device
            .children()
            .find(|n| n.has_tag_name(tag))
            .and_then(|n| n.text())
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    caps.model = text("model");
    caps.firmware = text("firmwareversion");

    caps.zones = elements(device, "zone")
        .filter(|z| attr(z, "value") != "0")
        .filter_map(|z| {
            // volstep="0": the TX-RZ50 counts in half steps (its panel shows 36.0 for
            // MVL 72), and volmax is given in panel units (82 = 82.0 = MVL 164).
            let volume_scale: u16 = if attr(&z, "volstep") == "0" { 2 } else { 1 };
            let volmax: u16 = attr(&z, "volmax").parse().ok()?;
            Some(ZoneCaps {
                zone: Zone(attr(&z, "id").parse().ok()?),
                name: attr(&z, "name").to_owned(),
                volume_max: volmax.checked_mul(volume_scale)?,
                volume_scale,
            })
        })
        .collect();

    caps.inputs = elements(device, "selector")
        .filter(|s| attr(s, "value") != "0")
        .map(|s| Input {
            id: attr(&s, "id").to_uppercase(),
            name: attr(&s, "name").trim().to_owned(),
            zones: zones_from_mask(attr(&s, "zone")),
            kind: input_kind(attr(&s, "id"), attr(&s, "iconid")),
        })
        .collect();

    // Bass and treble share one range on the receivers seen so far.
    caps.tone = elements(device, "control")
        .filter(|c| attr(c, "value") == "1" && attr(c, "id") == "Bass")
        .find_map(|c| {
            Some(ToneCaps {
                min: attr(&c, "min").parse().ok()?,
                max: attr(&c, "max").parse().ok()?,
            })
        });

    caps.mode_groups = elements(device, "control")
        .filter(|c| attr(c, "value") == "1")
        .filter_map(|c| {
            let name = attr(&c, "id").strip_prefix("LMD ")?.to_owned();
            let code = attr(&c, "code").to_uppercase();
            let family = match code.as_str() {
                "MOVIE" => ModeFamily::Movie,
                "MUSIC" => ModeFamily::Music,
                "GAME" => ModeFamily::Game,
                "04" | "THX" => ModeFamily::Thx,
                "00" | "STEREO" => ModeFamily::Stereo,
                "01" | "11" => ModeFamily::Direct,
                _ => ModeFamily::Other,
            };
            Some(ModeGroup {
                id: code,
                name,
                family,
            })
        })
        .collect();

    let mut tuner = TunerCaps::default();
    for t in elements(device, "tuner") {
        let kind = match attr(&t, "band") {
            "FM" => BandKind::Fm,
            "AM" => BandKind::Am,
            _ => continue,
        };
        let (min, max, step) = (
            attr(&t, "min").parse(),
            attr(&t, "max").parse(),
            attr(&t, "step").parse(),
        );
        if let (Ok(min), Ok(max), Ok(step)) = (min, max, step) {
            let input_id = if kind == BandKind::Fm {
                FM_INPUT
            } else {
                AM_INPUT
            };
            tuner.bands.push(Band {
                kind,
                input_id: input_id.into(),
                range_khz: Some((min, max)),
                step_khz: step,
            });
        }
    }
    if caps.input(DAB_INPUT).is_some() {
        tuner.bands.push(Band {
            kind: BandKind::Dab,
            input_id: DAB_INPUT.into(),
            range_khz: None,
            step_khz: 0,
        });
    }
    for p in elements(device, "preset") {
        tuner.preset_slots += 1;
        let band = match attr(&p, "band") {
            "1" => BandKind::Fm,
            "2" => BandKind::Dab,
            "3" => BandKind::Am,
            _ => continue,
        };
        let Ok(number) = u8::from_str_radix(attr(&p, "id"), 16) else {
            continue;
        };
        let freq_khz = match band {
            BandKind::Fm => attr(&p, "freq")
                .parse::<f64>()
                .ok()
                .map(|mhz| (mhz * 1000.0).round() as u32),
            BandKind::Am => attr(&p, "freq").parse().ok(),
            BandKind::Dab => None,
        };
        tuner.presets.push(Preset {
            number,
            name: attr(&p, "name").trim().to_owned(),
            band,
            freq_khz,
        });
    }
    caps.tuner = (!tuner.bands.is_empty()).then_some(tuner);
    Ok(())
}

fn elements<'a>(device: Node<'a, 'a>, tag: &'a str) -> impl Iterator<Item = Node<'a, 'a>> {
    device.descendants().filter(move |n| n.has_tag_name(tag))
}

fn attr<'a>(n: &Node<'a, 'a>, name: &str) -> &'a str {
    n.attribute(name).unwrap_or("")
}

/// `zone="07"`: bit 0 main, bit 1 zone 2, bit 2 zone 3.
fn zones_from_mask(mask: &str) -> Vec<Zone> {
    let m = u8::from_str_radix(mask, 16).unwrap_or(1);
    (0..3)
        .filter(|b| m & (1 << b) != 0)
        .map(|b| Zone(b + 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_tx_rz50_description() {
        let mut caps = Capabilities::default();
        parse(include_str!("../fixtures/nri-tx-rz50.xml"), &mut caps).unwrap();
        assert_eq!(caps.model, "TX-RZ50");
        assert_eq!(caps.zones.len(), 3);
        let main = caps.zone(Zone::MAIN).unwrap();
        // volmax="82" on the panel scale: 82.0, that is MVL 164 (0xA4).
        assert_eq!(main.volume_max, 164);
        assert_eq!(main.volume_scale, 2);
        assert_eq!(main.show_volume(main.volume_max), "82.0");
        assert_eq!(caps.inputs.len(), 14);
        assert_eq!(caps.input("2b").unwrap().name, "NET");
        assert_eq!(caps.input("05").unwrap().zones, [Zone::MAIN]);
        assert_eq!(caps.input("23").unwrap().kind, InputKind::Cd);
        assert_eq!(caps.input("2E").unwrap().kind, InputKind::Bluetooth);
        assert_eq!(caps.input("80").unwrap().kind, InputKind::FollowMain);
        // AUX shows the icon of another input.
        assert_eq!(caps.input("03").unwrap().kind, InputKind::Aux);
        let groups: Vec<&str> = caps.mode_groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(groups, ["MOVIE", "MUSIC", "GAME", "04"]);
        let tuner = caps.tuner.unwrap();
        assert_eq!(
            tuner.band(BandKind::Fm).unwrap().range_khz,
            Some((87_500, 108_000))
        );
        assert!(tuner.band(BandKind::Dab).is_some());
        assert_eq!(tuner.preset_slots, 40);
        assert_eq!(tuner.presets.len(), 4);
        assert_eq!(caps.tone, Some(ToneCaps { min: -10, max: 10 }));
        assert_eq!(tuner.presets[2].freq_khz, Some(93_300));
        assert_eq!(tuner.presets[3].name, "RADIO D");
        assert_eq!(tuner.presets[3].band, BandKind::Dab);
    }

    #[test]
    fn zone_masks() {
        assert_eq!(zones_from_mask("07"), [Zone(1), Zone(2), Zone(3)]);
        assert_eq!(zones_from_mask("06"), [Zone(2), Zone(3)]);
    }
}
