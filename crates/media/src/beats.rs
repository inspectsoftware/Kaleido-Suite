//! Finding a song's beats, for marks on its clip that edits snap to.
use kaleido_engine::SAMPLE_RATE as RATE;

const HOP: usize = 480;
const STEPS_PER_SECOND: f32 = RATE as f32 / HOP as f32;

/// How much louder each hundredth of a second is than the one before, low sounds (the
/// kick drum) counted twice: where a beat starts, it jumps.
fn onsets(sound: &[[f32; 2]]) -> Vec<f32> {
    let mut low = 0.0f32;
    let mut energies = Vec::with_capacity(sound.len() / HOP + 1);
    for chunk in sound.chunks(HOP) {
        let (mut all, mut bass) = (0.0f32, 0.0f32);
        for s in chunk {
            let mono = (s[0] + s[1]) * 0.5;
            low += (mono - low) * 0.02;
            all += mono * mono;
            bass += low * low;
        }
        energies.push((all + 2.0 * bass * 50.0).sqrt());
    }
    let mut flux = vec![0.0; energies.len()];
    for i in 1..energies.len() {
        flux[i] = (energies[i] - energies[i - 1]).max(0.0);
    }
    flux
}

/// The beat period, in hundredths of a second, between 60 and 180 beats a minute: the
/// shortest lag at which the onsets resemble themselves nearly as much as at any, since
/// a beat repeats at twice its period too.
fn period(flux: &[f32]) -> Option<usize> {
    let (shortest, longest) = ((STEPS_PER_SECOND * 60.0 / 180.0) as usize, (STEPS_PER_SECOND * 60.0 / 60.0) as usize);
    if flux.len() < longest * 4 {
        return None;
    }
    let scores: Vec<(usize, f32)> = (shortest..=longest).map(|lag| (lag, flux.iter().zip(&flux[lag..]).map(|(a, b)| a * b).sum::<f32>() / (flux.len() - lag) as f32)).collect();
    let best = scores.iter().map(|(_, score)| *score).fold(0.0, f32::max);
    if best <= 0.0 {
        return None;
    }
    let near = scores.iter().find(|(_, score)| *score >= best * 0.8).map(|(lag, _)| *lag)?;
    (near.saturating_sub(2)..=near + 2).filter_map(|lag| scores.iter().find(|(l, _)| *l == lag)).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(lag, _)| *lag)
}

/// The beats of `sound` (48 kHz stereo), in seconds: a steady grid at its tempo, placed
/// where its onsets line up best. Empty for sound with no steady beat.
pub fn beats(sound: &[[f32; 2]]) -> Vec<f32> {
    let flux = onsets(sound);
    let Some(step) = period(&flux) else { return Vec::new() };
    let phase = (0..step).max_by(|a, b| {
        let strength = |start: usize| flux.iter().skip(start).step_by(step).sum::<f32>();
        strength(*a).total_cmp(&strength(*b))
    });
    let Some(phase) = phase else { return Vec::new() };
    let nearby_onset = |i: usize| (i.saturating_sub(2)..=(i + 2).min(flux.len() - 1)).max_by(|a, b| flux[*a].total_cmp(&flux[*b])).unwrap_or(i);
    (phase..flux.len()).step_by(step).map(|i| nearby_onset(i) as f32 / STEPS_PER_SECOND).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_track_at_120_beats_a_minute_has_a_beat_every_half_second() {
        let mut sound = vec![[0.0f32; 2]; RATE as usize * 8];
        for beat in 0..16 {
            let at = (beat as f32 * 0.5 + 0.25) * RATE as f32;
            for i in 0..2400 {
                let decay = (-(i as f32) / 400.0).exp();
                let s = (i as f32 * 0.05).sin() * decay;
                sound[at as usize + i] = [s, s];
            }
        }
        let found = beats(&sound);
        assert!(found.len() >= 14, "{found:?}");
        for pair in found.windows(2) {
            assert!((pair[1] - pair[0] - 0.5).abs() < 0.03, "{found:?}");
        }
        assert!(found.iter().all(|t| ((t - 0.25) / 0.5 - ((t - 0.25) / 0.5).round()).abs() < 0.06), "on the clicks: {found:?}");
        assert!(beats(&vec![[0.0; 2]; RATE as usize * 8]).is_empty());
    }
}
