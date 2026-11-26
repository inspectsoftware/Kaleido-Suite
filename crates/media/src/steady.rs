//! What a clip's frames do from one to the next, measured once: how the whole picture
//! drifts and how bright each frame is; and from that, how to hold the picture still
//! and keep its light even.
use crate::track::Grey;
use kaleido_engine::Viewer;
use std::{path::Path, time::Duration};

/// A clip's motion and light, sampled every `step` seconds of its source from `start`.
#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Footage {
    pub start: f32,
    pub step: f32,
    /// How far the picture has drifted since the first sample, as parts of its width
    /// and height.
    pub drift: Vec<[f32; 2]>,
    /// The mean light of each sample, from 0 to 1.
    pub light: Vec<f32>,
}

fn halved(grey: &Grey) -> Grey {
    let (w, h) = ((grey.width / 2).max(1), (grey.height / 2).max(1));
    let at = |x: usize, y: usize| u16::from(grey.luma[y.min(grey.height - 1) * grey.width + x.min(grey.width - 1)]);
    let luma = (0..h).flat_map(|y| (0..w).map(move |x| ((at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1)) / 4) as u8)).collect();
    Grey { width: w, height: h, luma }
}

fn difference(before: &Grey, now: &Grey, dx: isize, dy: isize, stride: usize) -> f32 {
    let (w, h) = (before.width, before.height);
    let (mut sum, mut n) = (0u32, 0u32);
    for y in (h / 8..h - h / 8).step_by(stride) {
        for x in (w / 8..w - w / 8).step_by(stride) {
            let nx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
            let ny = (y as isize + dy).clamp(0, h as isize - 1) as usize;
            sum += u32::from(before.luma[y * w + x].abs_diff(now.luma[ny * w + nx]));
            n += 1;
        }
    }
    sum as f32 / n.max(1) as f32
}

fn least(before: &Grey, now: &Grey, around: (isize, isize), reach: isize, stride: usize) -> (isize, isize) {
    let mut best = (around, f32::MAX);
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let at = (around.0 + dx, around.1 + dy);
            let cost = difference(before, now, at.0, at.1, stride);
            if cost < best.1 {
                best = (at, cost);
            }
        }
    }
    best.0
}

fn refined(minus: f32, here: f32, plus: f32) -> f32 {
    let bend = minus - 2.0 * here + plus;
    if bend > 1e-6 { ((minus - plus) / (2.0 * bend)).clamp(-0.5, 0.5) } else { 0.0 }
}

/// How far the whole of `now` has moved from `before`, in pixels, found by the least
/// difference within `reach` pixels: first at a quarter of the size, then refined.
pub fn shift_between(before: &Grey, now: &Grey, reach: isize) -> (f32, f32) {
    if before.width != now.width || before.height != now.height || before.width < 16 || before.height < 16 {
        return (0.0, 0.0);
    }
    let (small_before, small_now) = (halved(&halved(before)), halved(&halved(now)));
    let rough = least(&small_before, &small_now, (0, 0), reach / 4 + 1, 1);
    let (x, y) = least(before, now, (rough.0 * 4, rough.1 * 4), 3, 2);
    let cost = |dx: isize, dy: isize| difference(before, now, x + dx, y + dy, 2);
    let here = cost(0, 0);
    (x as f32 + refined(cost(-1, 0), here, cost(1, 0)), y as f32 + refined(cost(0, -1), here, cost(0, 1)))
}

impl Footage {
    /// Measures pictures taken every `step` seconds from `start`, one after another.
    pub fn measure(frames: impl IntoIterator<Item = Grey>, start: f32, step: f32) -> Footage {
        let mut footage = Footage { start, step, drift: Vec::new(), light: Vec::new() };
        let mut before: Option<Grey> = None;
        let mut at = [0f32; 2];
        for now in frames {
            if let Some(before) = &before {
                let (dx, dy) = shift_between(before, &now, (now.width / 12).max(2) as isize);
                at = [at[0] + dx / now.width as f32, at[1] + dy / now.height as f32];
            }
            footage.drift.push(at);
            footage.light.push(now.luma.iter().map(|v| f32::from(*v)).sum::<f32>() / now.luma.len().max(1) as f32 / 255.0);
            before = Some(now);
        }
        footage
    }

    fn index(&self, at: f32) -> usize {
        (((at - self.start) / self.step.max(1e-3)).round().max(0.0) as usize).min(self.drift.len().saturating_sub(1))
    }

    fn smoothed(&self, values: &[f32], i: usize, reach: usize) -> f32 {
        let (lo, hi) = (i.saturating_sub(reach), (i + reach + 1).min(values.len()));
        values[lo..hi].iter().sum::<f32>() / (hi - lo).max(1) as f32
    }

    /// How to move the picture at source second `at` to hold it still, as parts of
    /// its width and height, and how much to enlarge it so its edges stay hidden, for
    /// a `strength` from 0 to 1.
    pub fn steadying(&self, at: f32, strength: f32) -> ([f32; 2], f32) {
        if self.drift.is_empty() || strength <= 0.0 {
            return ([0.0, 0.0], 1.0);
        }
        let reach = ((strength.min(1.0) * 1.5) / self.step.max(1e-3)).round().max(1.0) as usize;
        let axes: [Vec<f32>; 2] = std::array::from_fn(|k| self.drift.iter().map(|d| d[k]).collect());
        let hold = |i: usize| -> [f32; 2] { std::array::from_fn(|k| self.smoothed(&axes[k], i, reach) - axes[k][i]) };
        let most = (0..self.drift.len()).map(hold).fold(0f32, |m, h| m.max(h[0].abs()).max(h[1].abs()));
        (hold(self.index(at)), (1.0 + 2.0 * most).min(1.5))
    }

    /// The change of exposure, in stops, that gives the frame at source second `at`
    /// the light of the frames around it.
    pub fn deflicker(&self, at: f32) -> f32 {
        if self.light.is_empty() {
            return 0.0;
        }
        let i = self.index(at);
        let reach = (0.5 / self.step.max(1e-3)).round().max(1.0) as usize;
        let (even, here) = (self.smoothed(&self.light, i, reach), self.light[i]);
        if here < 1e-3 || even < 1e-3 { 0.0 } else { (even / here).log2().clamp(-1.0, 1.0) }
    }
}

/// Measures `file` from `start` to `end` seconds of its source, a frame each `1 / fps`
/// seconds (at most 30 a second).
pub fn measure_file(file: &Path, start: f32, end: f32, fps: f32) -> Result<Footage, String> {
    let mut viewer = Viewer::open_within(file, (240, 240)).ok_or_else(|| format!("Could not open {}", file.display()))?;
    let step = 1.0 / fps.clamp(1.0, 30.0);
    let count = (((end - start) / step).ceil() as usize).max(1);
    let frames = (0..count).map_while(|i| {
        let (w, h, rgba) = viewer.frame_mode(Duration::from_secs_f32((start + i as f32 * step).max(0.0)), true)?;
        Some(Grey::from_rgba(w, h, &rgba))
    });
    let footage = Footage::measure(frames, start, step);
    if footage.drift.len() < 2 { Err("Too few pictures could be read from the clip".to_owned()) } else { Ok(footage) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(shift: (f32, f32), light: f32) -> Grey {
        let (w, h) = (160, 90);
        let luma = (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let (u, v) = (x as f32 + shift.0, y as f32 + shift.1);
                    let pattern = ((u * 0.21).sin() * (v * 0.17).cos() + (u * 0.05 + v * 0.08).sin()) * 50.0 + 120.0;
                    (pattern * light).clamp(0.0, 255.0) as u8
                })
            })
            .collect();
        Grey { width: w, height: h, luma }
    }

    #[test]
    fn the_whole_picture_s_shift_is_found() {
        let (dx, dy) = shift_between(&scene((0.0, 0.0), 1.0), &scene((-4.0, 3.0), 1.0), 10);
        assert!((dx - 4.0).abs() < 0.6 && (dy + 3.0).abs() < 0.6, "{dx} {dy}");
    }

    #[test]
    fn shaking_footage_is_held_still_and_flicker_evened() {
        let shake = |i: usize| ((i as f32 * 1.7).sin() * 3.0, (i as f32 * 2.3).cos() * 2.0);
        let frames: Vec<Grey> = (0..40).map(|i| scene(shake(i), if i == 20 { 1.25 } else { 1.0 })).collect();
        let footage = Footage::measure(frames, 0.0, 1.0 / 25.0);
        assert_eq!(footage.drift.len(), 40);
        let (hold, zoom) = footage.steadying(10.0 / 25.0, 1.0);
        let drift = footage.drift[10];
        let still = [drift[0] + hold[0], drift[1] + hold[1]];
        let mean: [f32; 2] = std::array::from_fn(|k| footage.drift.iter().map(|d| d[k]).sum::<f32>() / 40.0);
        assert!((still[0] - mean[0]).abs() < 0.01 && (still[1] - mean[1]).abs() < 0.01, "held near the steady path: {still:?} {mean:?}");
        assert!(zoom > 1.0 && zoom <= 1.5);
        assert!(footage.deflicker(20.0 / 25.0) < -0.15, "the bright frame is brought down");
        assert!(footage.deflicker(5.0 / 25.0).abs() < 0.05, "an even frame is left alone");
    }
}
