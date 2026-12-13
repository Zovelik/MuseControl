//! The receiver's settings as the Réglages screen shows them: which ones, grouped how,
//! with which choices, and what the user just asked for (docs/RECEIVER-SETTINGS.md
//! says which settings the TX-RZ50 answers to).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// How a setting is changed.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// Off / on: the two values.
    Toggle(&'static str, &'static str),
    /// One of a few values, each with its label.
    Choice(&'static [(&'static str, &'static str)]),
    /// Up and down steps; the value is written by the function.
    Step(fn(&str) -> String),
}

#[derive(Debug, Clone, Copy)]
pub struct Def {
    pub code: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub note: &'static str,
    pub kind: Kind,
    /// Asked for confirmation first: a wrong value can cut the picture or the network.
    pub risky: bool,
}

const OFF_ON: Kind = Kind::Toggle("00", "01");

pub const SOUND: &str = "SON";
pub const LEVELS: &str = "NIVEAUX";
pub const DISPLAY: &str = "AFFICHAGE ET MINUTERIE";
pub const HDMI: &str = "HDMI ET RÉSEAU";

pub const DEFS: &[Def] = &[
    Def {
        code: "LTN",
        group: SOUND,
        title: "Late Night",
        note: "Réduit les écarts de volume des pistes Dolby, pour écouter tard",
        kind: Kind::Choice(&[
            ("00", "Arrêt"),
            ("01", "Faible"),
            ("02", "Fort"),
            ("03", "Auto"),
        ]),
        risky: false,
    },
    Def {
        code: "MOT",
        group: SOUND,
        title: "Music Optimizer",
        note: "Améliore les sources compressées (MP3, Bluetooth)",
        kind: OFF_ON,
        risky: false,
    },
    Def {
        code: "RAS",
        group: SOUND,
        title: "Filtre cinéma",
        note: "Adoucit les aigus des bandes-son mixées pour les salles",
        kind: OFF_ON,
        risky: false,
    },
    Def {
        code: "CTS",
        group: SOUND,
        title: "Center Spread",
        note: "Élargit la voix centrale en Dolby Surround",
        kind: OFF_ON,
        risky: false,
    },
    Def {
        code: "DGF",
        group: SOUND,
        title: "Filtre numérique",
        note: "Filtre des convertisseurs",
        kind: Kind::Choice(&[
            ("00", "Lent"),
            ("01", "Raide"),
            ("02", "Court"),
            ("03", "Auto"),
        ]),
        risky: false,
    },
    Def {
        code: "AVS",
        group: SOUND,
        title: "Synchro A/V",
        note: "Retarde le son pour suivre l'image",
        kind: Kind::Step(av_sync_text),
        risky: false,
    },
    Def {
        code: "DLC",
        group: SOUND,
        title: "Dialogues",
        note: "Renforce les dialogues (DTS:X)",
        kind: Kind::Step(dialog_text),
        risky: false,
    },
    Def {
        code: "CTL",
        group: LEVELS,
        title: "Centrale",
        note: "Niveau de l'enceinte centrale, jusqu'à la mise en veille",
        kind: Kind::Step(level_text),
        risky: false,
    },
    Def {
        code: "SWL",
        group: LEVELS,
        title: "Caisson de basses",
        note: "Niveau du caisson, jusqu'à la mise en veille",
        kind: Kind::Step(level_text),
        risky: false,
    },
    Def {
        code: "DIM",
        group: DISPLAY,
        title: "Afficheur",
        note: "Luminosité de l'afficheur de l'ampli",
        kind: Kind::Choice(&[("00", "Lumineux"), ("01", "Atténué"), ("02", "Sombre")]),
        risky: false,
    },
    Def {
        code: "SLP",
        group: DISPLAY,
        title: "Mise en veille",
        note: "L'ampli se met en veille après ce délai",
        kind: Kind::Choice(&[
            ("OFF", "Arrêt"),
            ("1E", "30 min"),
            ("3C", "60 min"),
            ("5A", "90 min"),
        ]),
        risky: false,
    },
    Def {
        code: "HDO",
        group: HDMI,
        title: "Sortie HDMI",
        note: "Prise HDMI qui envoie l'image",
        kind: Kind::Choice(&[
            ("01", "Principale"),
            ("02", "Secondaire"),
            ("03", "Les deux"),
            ("00", "Aucune"),
        ]),
        risky: true,
    },
    Def {
        code: "HAO",
        group: HDMI,
        title: "Son vers la télé",
        note: "Le son passe aussi par la sortie HDMI",
        kind: Kind::Choice(&[("00", "Arrêt"), ("01", "Marche"), ("02", "Auto")]),
        risky: true,
    },
    Def {
        code: "ARC",
        group: HDMI,
        title: "Retour audio (ARC)",
        note: "Le son de la télé revient à l'ampli",
        kind: Kind::Toggle("00", "01"),
        risky: true,
    },
    Def {
        code: "CEC",
        group: HDMI,
        title: "HDMI CEC",
        note: "La télé et l'ampli se commandent l'un l'autre",
        kind: OFF_ON,
        risky: true,
    },
    Def {
        code: "NSB",
        group: HDMI,
        title: "Veille réseau",
        note: "Arrêtée, l'ampli ne peut plus être allumé depuis ce PC",
        kind: Kind::Toggle("OFF", "ON"),
        risky: true,
    },
];

pub fn def(code: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.code == code)
}

/// "+005" → "+5 ms".
pub fn av_sync_text(v: &str) -> String {
    let n: i32 = v.trim_start_matches('+').parse().unwrap_or(0);
    if n > 0 {
        format!("+{n} ms")
    } else {
        format!("{n} ms")
    }
}

/// "02" → "+2 dB".
pub fn dialog_text(v: &str) -> String {
    match v.parse::<u8>().unwrap_or(0) {
        0 => "0 dB".into(),
        n => format!("+{n} dB"),
    }
}

/// Half-decibel steps in hexadecimal: "+03" → "+1,5 dB", "000" → "0 dB".
pub fn level_text(v: &str) -> String {
    let (sign, digits) = if v.starts_with(['+', '-']) {
        v.split_at(1)
    } else {
        ("+", v)
    };
    let n = i32::from_str_radix(digits, 16).unwrap_or(0) * if sign == "-" { -1 } else { 1 };
    if n == 0 {
        return "0 dB".into();
    }
    let text = format!("{:+.1} dB", n as f32 / 2.0).replace('.', ",");
    text.replace(",0 dB", " dB")
}

/// A setting as shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub code: &'static str,
    pub title: &'static str,
    pub note: String,
    /// 0 toggle, 1 choice, 2 steps.
    pub kind: i32,
    pub labels: Vec<&'static str>,
    /// The chosen label's index (on for toggles is 1), -1 when the value is none of them.
    pub index: i32,
    /// The value as text (steps; also an unlisted value of a choice).
    pub text: String,
    pub pending: bool,
    pub risky: bool,
}

/// What the user asked for, until the receiver shows it.
#[derive(Debug, Default)]
pub struct Targets {
    asked: HashMap<&'static str, Asked>,
}

#[derive(Debug)]
struct Asked {
    /// The value asked for; None for a step (any change ends the wait).
    value: Option<String>,
    before: Option<String>,
    at: Instant,
}

/// Longest wait for the receiver to show a change.
const WAIT: Duration = Duration::from_secs(3);

impl Targets {
    pub fn ask(
        &mut self,
        code: &'static str,
        value: Option<String>,
        before: Option<String>,
        now: Instant,
    ) {
        self.asked.insert(
            code,
            Asked {
                value,
                before,
                at: now,
            },
        );
    }

    /// The receiver refused: the setting shows its value again.
    pub fn refuse(&mut self, code: &str) -> bool {
        self.asked.remove(code).is_some()
    }

    pub fn active(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Drops the waits that ended: shown by the receiver, or too long.
    fn settle(&mut self, settings: &BTreeMap<String, String>, now: Instant) {
        self.asked.retain(|code, a| {
            let actual = settings.get(*code);
            let done = match &a.value {
                Some(v) => actual == Some(v),
                None => actual != a.before.as_ref(),
            };
            !done && now.duration_since(a.at) < WAIT
        });
    }

    /// The settings to show, by group, in the order of [`DEFS`]; those the receiver has
    /// not given are left out (Dialogues too while the sound has no dialogue control).
    pub fn groups(
        &mut self,
        settings: &BTreeMap<String, String>,
        now: Instant,
    ) -> Vec<(&'static str, Vec<Item>)> {
        self.settle(settings, now);
        let mut groups: Vec<(&'static str, Vec<Item>)> = Vec::new();
        for d in DEFS {
            let Some(actual) = settings.get(d.code) else {
                continue;
            };
            if d.code == "DLC" && settings.get("DCE").map(String::as_str) != Some("01") {
                continue;
            }
            let asked = self.asked.get(d.code);
            let shown = asked
                .and_then(|a| a.value.clone())
                .unwrap_or(actual.clone());
            let mut note = d.note.to_owned();
            let (kind, labels, index, text) = match d.kind {
                Kind::Toggle(off, on) => (
                    0,
                    vec!["Arrêt", "Marche"],
                    if shown == on {
                        1
                    } else if shown == off {
                        0
                    } else {
                        -1
                    },
                    String::new(),
                ),
                Kind::Choice(choices) => {
                    let index = choices.iter().position(|(v, _)| *v == shown);
                    if d.code == "SLP" && index.is_none() {
                        // Counting down: the minutes left.
                        if let Ok(m) = u32::from_str_radix(&shown, 16) {
                            note = crate::i18n::fill("Veille dans {} min", &[&m]);
                        }
                    }
                    (
                        1,
                        choices.iter().map(|(_, l)| *l).collect(),
                        index.map_or(-1, |i| i as i32),
                        String::new(),
                    )
                }
                Kind::Step(text) => (2, Vec::new(), -1, text(&shown)),
            };
            let item = Item {
                code: d.code,
                title: d.title,
                note,
                kind,
                labels,
                index,
                text,
                pending: asked.is_some(),
                risky: d.risky,
            };
            match groups.iter_mut().find(|(g, _)| *g == d.group) {
                Some((_, items)) => items.push(item),
                None => groups.push((d.group, vec![item])),
            }
        }
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn values_written_for_people() {
        assert_eq!(av_sync_text("0000"), "0 ms");
        assert_eq!(av_sync_text("+005"), "+5 ms");
        assert_eq!(level_text("000"), "0 dB");
        assert_eq!(level_text("+03"), "+1,5 dB");
        assert_eq!(level_text("-0A"), "-5 dB");
        assert_eq!(dialog_text("03"), "+3 dB");
    }

    #[test]
    fn grouped_and_waiting_for_the_receiver() {
        let mut t = Targets::default();
        let now = Instant::now();
        let mut s = settings(&[
            ("DIM", "00"),
            ("MOT", "01"),
            ("AVS", "0000"),
            ("DLC", "00"),
            ("DCE", "00"),
            ("SLP", "2D"),
        ]);
        let g = t.groups(&s, now);
        let names: Vec<_> = g.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, [SOUND, DISPLAY], "only what the receiver gave");
        assert!(
            g[0].1.iter().all(|i| i.code != "DLC"),
            "no dialogue control now"
        );
        let slp = g[1].1.iter().find(|i| i.code == "SLP").unwrap();
        assert_eq!((slp.index, slp.note.as_str()), (-1, "Veille dans 45 min"));
        // A choice shows at once, until the receiver says the same.
        t.ask("DIM", Some("02".into()), Some("00".into()), now);
        let dim = |t: &mut Targets, s: &BTreeMap<String, String>, at| {
            t.groups(s, at)
                .into_iter()
                .flat_map(|(_, i)| i)
                .find(|i| i.code == "DIM")
                .unwrap()
        };
        let d = dim(&mut t, &s, now);
        assert_eq!((d.index, d.pending), (2, true));
        s.insert("DIM".into(), "02".into());
        assert!(!dim(&mut t, &s, now).pending);
        // A step waits for any change, and gives up after a while.
        t.ask("AVS", None, Some("0000".into()), now);
        assert!(t.active());
        t.groups(&s, now + WAIT);
        assert!(!t.active());
        // Refused: the value shows again.
        t.ask("DIM", Some("00".into()), Some("02".into()), now);
        assert!(t.refuse("DIM"));
        assert_eq!(dim(&mut t, &s, now).index, 2);
    }
}
