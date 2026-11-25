//! Loudness as broadcasters and streaming sites measure it (ITU-R BS.1770, EBU R128):
//! the sound weighted the way ears hear it, in 400 ms blocks, quiet blocks left out.

/// A biquad filter in direct form I.
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self { b, a, x: [0.0; 2], y: [0.0; 2] }
    }

    fn run(&mut self, input: f64) -> f64 {
        let out = self.b[0] * input + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [input, self.x[0]];
        self.y = [out, self.y[0]];
        out
    }
}

/// The two K-weighting stages of BS.1770 at 48 kHz: a high shelf for the head, a high
/// pass for the low end.
fn k_weighting() -> [Biquad; 2] {
    [
        Biquad::new([1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585]),
        Biquad::new([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]),
    ]
}

/// What the measurement found: integrated loudness in LUFS (None for silence) and the
/// highest sample, in dBFS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    pub integrated: Option<f32>,
    pub peak: f32,
}

/// Measures 48 kHz stereo sound.
pub fn measure(sound: &[[f32; 2]]) -> Loudness {
    let mut filters = [k_weighting(), k_weighting()];
    let weighted: Vec<f64> = sound
        .iter()
        .map(|s| {
            let left = filters[0].iter_mut().fold(s[0] as f64, |v, f| f.run(v));
            let right = filters[1].iter_mut().fold(s[1] as f64, |v, f| f.run(v));
            left * left + right * right
        })
        .collect();
    let peak = sound.iter().fold(0.0f32, |most, s| most.max(s[0].abs()).max(s[1].abs()));
    let peak = if peak > 0.0 { 20.0 * peak.log10() } else { f32::NEG_INFINITY };
    let (block, hop) = (19_200, 4_800);
    let blocks: Vec<f64> = (0..weighted.len().saturating_sub(block) / hop + usize::from(weighted.len() >= block)).map(|i| weighted[i * hop..i * hop + block].iter().sum::<f64>() / block as f64).collect();
    let lufs = |power: f64| -0.691 + 10.0 * power.log10();
    let audible: Vec<f64> = blocks.into_iter().filter(|p| *p > 0.0 && lufs(*p) > -70.0).collect();
    if audible.is_empty() {
        return Loudness { integrated: None, peak };
    }
    let mean = |powers: &[f64]| powers.iter().sum::<f64>() / powers.len() as f64;
    let gate = lufs(mean(&audible)) - 10.0;
    let kept: Vec<f64> = audible.into_iter().filter(|p| lufs(*p) > gate).collect();
    Loudness { integrated: (!kept.is_empty()).then(|| lufs(mean(&kept)) as f32), peak }
}

/// The gain, in decibels, that brings sound measured as `found` to `target` LUFS
/// without its highest sample going over -1 dBFS.
pub fn gain_to(found: Loudness, target: f32) -> f32 {
    let Some(integrated) = found.integrated else { return 0.0 };
    (target - integrated).min(-1.0 - found.peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: f32, secs: f32) -> Vec<[f32; 2]> {
        (0..(48_000.0 * secs) as usize).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 48_000.0).sin() * amplitude).map(|s| [s, s]).collect()
    }

    #[test]
    fn a_1khz_tone_at_minus_20_dbfs_measures_minus_20_lufs() {
        let found = measure(&tone(0.1, 5.0));
        assert!((found.integrated.unwrap() - -20.0).abs() < 0.2, "{found:?}");
        assert!((found.peak - -20.0).abs() < 0.05);
        assert_eq!(measure(&vec![[0.0; 2]; 48_000 * 2]).integrated, None);
    }

    #[test]
    fn quiet_stretches_do_not_pull_the_measure_down() {
        let mut sound = tone(0.1, 5.0);
        sound.extend(tone(0.001, 20.0));
        assert!((measure(&sound).integrated.unwrap() - -20.0).abs() < 0.3);
    }

    #[test]
    fn the_gain_to_a_target_stops_short_of_clipping() {
        let found = Loudness { integrated: Some(-23.0), peak: -6.0 };
        assert_eq!(gain_to(found, -24.0), -1.0);
        assert_eq!(gain_to(found, -14.0), 5.0, "the peak would pass -1 dBFS past five decibels");
    }
}
