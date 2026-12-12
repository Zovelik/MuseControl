//! What the user just asked for, shown in place of the receiver's state until the
//! receiver has caught up.
//!
//! The receiver answers each command after a while, and while the knob is turning its
//! answers describe values the user has already left behind. So the window shows the
//! user's own target for a short time after each action, and the receiver's state again
//! once things have settled. Kept free of Slint so it can be tested.

use std::time::{Duration, Instant};

use amp::Zone;

/// How long after the last turn of the knob the window keeps showing the user's target.
pub const VOLUME_HOLD: Duration = Duration::from_millis(1500);
/// How long a clicked listening mode waits for the receiver's confirmation.
pub const MODE_HOLD: Duration = Duration::from_secs(3);
/// How long a notice stays in the status line.
pub const NOTICE_HOLD: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq)]
struct Volume {
    zone: Zone,
    level: u16,
    at: Instant,
}

#[derive(Debug, Clone, PartialEq)]
struct Mode {
    id: String,
    name: String,
    at: Instant,
}

/// A listening mode waiting for the receiver's confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMode {
    pub id: String,
    pub name: String,
}

/// The two tone controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Bass = 0,
    Treble = 1,
}

#[derive(Debug, Default)]
pub struct Intents {
    volume: Option<Volume>,
    tone: [Option<(i8, Instant)>; 2],
    mode: Option<Mode>,
    notice: Option<(String, Instant)>,
}

impl Intents {
    /// The user set the volume of `zone` to `level` (already within the zone's range).
    pub fn set_volume(&mut self, zone: Zone, level: u16, now: Instant) {
        self.volume = Some(Volume {
            zone,
            level,
            at: now,
        });
    }

    /// One step of the wheel from the volume currently shown. Returns the new target, or
    /// None while the volume is unknown.
    pub fn step_volume(
        &mut self,
        zone: Zone,
        actual: Option<u16>,
        delta: i32,
        max: u16,
        now: Instant,
    ) -> Option<u16> {
        let shown = self.volume(zone, actual, now)?;
        let level = (i32::from(shown) + delta).clamp(0, i32::from(max)) as u16;
        self.set_volume(zone, level, now);
        Some(level)
    }

    /// The volume to show for `zone`: the user's target for a while after the last
    /// change, the receiver's value otherwise.
    pub fn volume(&mut self, zone: Zone, actual: Option<u16>, now: Instant) -> Option<u16> {
        match &self.volume {
            Some(v) if now.duration_since(v.at) < VOLUME_HOLD => {
                if v.zone == zone {
                    return Some(v.level);
                }
            }
            Some(_) => self.volume = None,
            None => {}
        }
        actual
    }

    /// Forgets the volume target (another zone was selected).
    pub fn drop_volume(&mut self) {
        self.volume = None;
    }

    /// The user clicked a listening mode.
    pub fn select_mode(&mut self, id: &str, name: &str, now: Instant) {
        self.mode = Some(Mode {
            id: id.to_uppercase(),
            name: name.to_string(),
            at: now,
        });
    }

    /// The clicked mode while the receiver has not confirmed it yet. Once the receiver
    /// reports it, or once the wait is over, the receiver's mode is shown again; in the
    /// second case a notice says the mode was not accepted.
    pub fn pending_mode(&mut self, actual: Option<&str>, now: Instant) -> Option<PendingMode> {
        let m = self.mode.as_ref()?;
        if actual.is_some_and(|a| a.eq_ignore_ascii_case(&m.id)) {
            self.mode = None;
            return None;
        }
        if now.duration_since(m.at) < MODE_HOLD {
            return Some(PendingMode {
                id: m.id.clone(),
                name: m.name.clone(),
            });
        }
        self.refuse_mode(now);
        None
    }

    /// The receiver answered that it cannot switch mode now.
    pub fn refuse_mode(&mut self, now: Instant) {
        if let Some(m) = self.mode.take() {
            self.notice = Some((
                format!(
                    "L'ampli n'a pas accepté « {} » avec l'entrée ou le signal actuels",
                    m.name
                ),
                now,
            ));
        }
    }

    /// The notice to show in the status line, if any is still fresh.
    pub fn notice(&mut self, now: Instant) -> Option<String> {
        match &self.notice {
            Some((text, at)) if now.duration_since(*at) < NOTICE_HOLD => Some(text.clone()),
            Some(_) => {
                self.notice = None;
                None
            }
            None => None,
        }
    }

    /// The user set a tone control (already within its range).
    pub fn set_tone(&mut self, which: Tone, value: i8, now: Instant) {
        self.tone[which as usize] = Some((value, now));
    }

    /// The tone value to show: the user's target for a while after the last change,
    /// the receiver's value otherwise.
    pub fn tone(&mut self, which: Tone, actual: Option<i8>, now: Instant) -> Option<i8> {
        let slot = &mut self.tone[which as usize];
        match *slot {
            Some((v, at)) if now.duration_since(at) < VOLUME_HOLD => Some(v),
            Some(_) => {
                *slot = None;
                actual
            }
            None => actual,
        }
    }

    /// True while something is waiting to expire: the window must keep refreshing.
    pub fn active(&self) -> bool {
        self.volume.is_some()
            || self.mode.is_some()
            || self.notice.is_some()
            || self.tone.iter().any(Option::is_some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Zone = Zone(1);

    #[test]
    fn volume_target_wins_until_it_settles() {
        let t0 = Instant::now();
        let mut i = Intents::default();
        assert_eq!(i.volume(MAIN, Some(40), t0), Some(40));

        i.set_volume(MAIN, 45, t0);
        // The receiver's echoes of older values are not shown while the knob turns.
        assert_eq!(
            i.volume(MAIN, Some(42), t0 + Duration::from_millis(200)),
            Some(45)
        );
        assert_eq!(i.volume(Zone(2), Some(80), t0), Some(80));
        // Once settled, the receiver's value is shown again.
        assert_eq!(i.volume(MAIN, Some(45), t0 + VOLUME_HOLD), Some(45));
        assert!(!i.active());
        assert_eq!(i.volume(MAIN, Some(44), t0 + VOLUME_HOLD), Some(44));
    }

    #[test]
    fn wheel_steps_add_up_from_the_shown_value() {
        let t0 = Instant::now();
        let mut i = Intents::default();
        assert_eq!(i.step_volume(MAIN, None, 1, 82, t0), None);
        assert_eq!(i.step_volume(MAIN, Some(40), 1, 82, t0), Some(41));
        // The receiver still says 40: the next step starts from 41, not from 40.
        assert_eq!(i.step_volume(MAIN, Some(40), 1, 82, t0), Some(42));
        assert_eq!(i.step_volume(MAIN, Some(40), 1, 42, t0), Some(42));
        i.set_volume(MAIN, 0, t0);
        assert_eq!(i.step_volume(MAIN, Some(40), -1, 82, t0), Some(0));
    }

    #[test]
    fn mode_pending_until_confirmed() {
        let t0 = Instant::now();
        let mut i = Intents::default();
        i.select_mode("0c", "All Ch Stereo", t0);
        let p = i.pending_mode(Some("00"), t0).unwrap();
        assert_eq!(p.id, "0C");
        assert_eq!(p.name, "All Ch Stereo");
        assert_eq!(
            i.pending_mode(Some("0C"), t0 + Duration::from_millis(300)),
            None
        );
        assert_eq!(i.notice(t0), None);
        assert!(!i.active());
    }

    #[test]
    fn mode_not_accepted_gives_a_notice() {
        let t0 = Instant::now();
        let mut i = Intents::default();
        i.select_mode("84", "Dolby Surround THX Cinema", t0);
        assert_eq!(i.pending_mode(Some("00"), t0 + MODE_HOLD), None);
        let n = i.notice(t0 + MODE_HOLD).unwrap();
        assert!(n.contains("Dolby Surround THX Cinema"), "{n}");
        assert_eq!(i.notice(t0 + MODE_HOLD + NOTICE_HOLD), None);

        // An explicit refusal from the receiver ends the wait at once.
        i.select_mode("42", "THX Cinema", t0);
        i.refuse_mode(t0);
        assert_eq!(i.pending_mode(Some("00"), t0), None);
        assert!(i.notice(t0).unwrap().contains("THX Cinema"));
    }

    #[test]
    fn tone_target_wins_until_it_settles() {
        let t0 = Instant::now();
        let mut i = Intents::default();
        assert_eq!(i.tone(Tone::Bass, Some(5), t0), Some(5));
        i.set_tone(Tone::Bass, 7, t0);
        assert_eq!(i.tone(Tone::Bass, Some(5), t0), Some(7));
        assert_eq!(i.tone(Tone::Treble, Some(1), t0), Some(1));
        assert!(i.active());
        assert_eq!(i.tone(Tone::Bass, Some(6), t0 + VOLUME_HOLD), Some(6));
        assert!(!i.active());
    }
}
