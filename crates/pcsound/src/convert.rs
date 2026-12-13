//! From the device's mix format to what the receiver plays: stereo, 16-bit, at
//! 44.1 or 48 kHz (both listed by the TX-RZ50 for `audio/L16`).

/// How the device's samples are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    F32,
    I16,
    /// 24 bits in 32 (or real 32-bit integers).
    I32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixFormat {
    pub kind: SampleKind,
    pub channels: u16,
    pub rate: u32,
}

impl MixFormat {
    pub fn bytes_per_frame(&self) -> usize {
        let b = match self.kind {
            SampleKind::I16 => 2,
            SampleKind::F32 | SampleKind::I32 => 4,
        };
        b * self.channels as usize
    }

    /// The rate of the stream: the device's when the receiver takes it, else 48 kHz.
    pub fn stream_rate(&self) -> u32 {
        match self.rate {
            44_100 | 48_000 => self.rate,
            _ => 48_000,
        }
    }
}

fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// One sample of channel `c` in frame `f`, as -1.0..1.0.
fn sample(data: &[u8], fmt: &MixFormat, f: usize, c: usize) -> f32 {
    let i = f * fmt.channels as usize + c;
    match fmt.kind {
        SampleKind::F32 => f32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()),
        SampleKind::I16 => {
            f32::from(i16::from_le_bytes(
                data[i * 2..i * 2 + 2].try_into().unwrap(),
            )) / 32768.0
        }
        SampleKind::I32 => {
            i32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()) as f32 / 2_147_483_648.0
        }
    }
}

/// Device frames to stereo float frames: mono is doubled, more channels keep the
/// front left and right.
pub fn to_stereo(data: &[u8], fmt: &MixFormat) -> Vec<[f32; 2]> {
    let frames = data.len() / fmt.bytes_per_frame().max(1);
    (0..frames)
        .map(|f| {
            let l = sample(data, fmt, f, 0);
            let r = if fmt.channels > 1 {
                sample(data, fmt, f, 1)
            } else {
                l
            };
            [l, r]
        })
        .collect()
}

/// Linear resampling from `from` to `to` Hz, keeping its position between calls.
#[derive(Debug, Clone)]
pub struct Resampler {
    step: f64,
    pos: f64,
    last: [f32; 2],
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            step: f64::from(from) / f64::from(to),
            pos: 0.0,
            last: [0.0; 2],
        }
    }

    /// Interleaved 16-bit stereo at the target rate.
    pub fn run(&mut self, input: &[[f32; 2]], out: &mut Vec<i16>) {
        if (self.step - 1.0).abs() < f64::EPSILON {
            for [l, r] in input {
                out.extend_from_slice(&[to_i16(*l), to_i16(*r)]);
            }
            return;
        }
        // Positions count from the last frame of the previous call (index 0 here),
        // followed by this call's frames.
        let len = input.len() + 1;
        let at = |i: usize| if i == 0 { self.last } else { input[i - 1] };
        while self.pos + 1.0 < len as f64 {
            let i = self.pos.floor() as usize;
            let t = (self.pos - self.pos.floor()) as f32;
            let (a, b) = (at(i), at(i + 1));
            out.push(to_i16(a[0] + (b[0] - a[0]) * t));
            out.push(to_i16(a[1] + (b[1] - a[1]) * t));
            self.pos += self.step;
        }
        if let Some(l) = input.last() {
            self.last = *l;
        }
        self.pos -= input.len() as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    #[test]
    fn mix_formats_to_stereo() {
        let fmt = MixFormat {
            kind: SampleKind::F32,
            channels: 6,
            rate: 48_000,
        };
        let data = f32_bytes(&[0.5, -0.5, 0.9, 0.9, 0.9, 0.9, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(to_stereo(&data, &fmt), [[0.5, -0.5], [1.5, 0.0]]);
        let mono = MixFormat {
            kind: SampleKind::I16,
            channels: 1,
            rate: 44_100,
        };
        assert_eq!(to_stereo(&16384i16.to_le_bytes(), &mono), [[0.5, 0.5]]);
        assert_eq!(mono.stream_rate(), 44_100);
        assert_eq!(
            MixFormat {
                rate: 96_000,
                ..fmt
            }
            .stream_rate(),
            48_000
        );

        let mut out = Vec::new();
        Resampler::new(48_000, 48_000).run(&[[0.5, -2.0]], &mut out);
        assert_eq!(out, [16384, -32767], "clipped, not wrapped");
    }

    #[test]
    fn resampling_keeps_the_rate_across_calls() {
        let mut r = Resampler::new(96_000, 48_000);
        let input: Vec<[f32; 2]> = (0..960).map(|i| [i as f32 / 1000.0, 0.0]).collect();
        let mut out = Vec::new();
        for chunk in input.chunks(97) {
            r.run(chunk, &mut out);
        }
        let frames = out.len() / 2;
        assert!((479..=481).contains(&frames), "{frames} frames for 10 ms");
        // A ramp stays a ramp (every other input sample).
        let l: Vec<i16> = out.iter().step_by(2).copied().collect();
        assert!(
            l[1..].windows(2).all(|w| (w[1] - w[0] - 66).abs() <= 1),
            "{:?}",
            &l[..8]
        );
    }
}
