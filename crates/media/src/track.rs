//! Following a part of the picture from frame to frame, for windows that stay on
//! what they cover.
use kaleido_engine::Viewer;
use std::{path::Path, time::Duration};

/// A picture in grey, a byte a pixel, row after row.
pub struct Grey {
    pub width: usize,
    pub height: usize,
    pub luma: Vec<u8>,
}

impl Grey {
    pub fn from_rgba(width: usize, height: usize, rgba: &[u8]) -> Grey {
        let luma = rgba.chunks_exact(4).map(|p| ((u16::from(p[0]) + 2 * u16::from(p[1]) + u16::from(p[2])) / 4) as u8).collect();
        Grey { width, height, luma }
    }

    fn at(&self, x: isize, y: isize) -> u8 {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        self.luma[y * self.width + x]
    }
}

/// Where the patch of `half` pixels each way around `start` in the first of `frames`
/// is in each of them, found by the least difference within `reach` pixels of where
/// it was in the frame before, the patch taken anew from each frame it is found in.
pub fn follow(frames: &[&Grey], start: (isize, isize), half: (isize, isize), reach: isize) -> Vec<(isize, isize)> {
    let mut at = start;
    let mut path = vec![start];
    for pair in frames.windows(2) {
        let (before, now) = (&pair[0], &pair[1]);
        let cost = |dx: isize, dy: isize| -> u32 {
            let mut sum = 0u32;
            for y in (-half.1..=half.1).step_by(2) {
                for x in (-half.0..=half.0).step_by(2) {
                    sum += u32::from(before.at(at.0 + x, at.1 + y).abs_diff(now.at(at.0 + x + dx, at.1 + y + dy)));
                }
            }
            sum
        };
        let mut best = ((0, 0), cost(0, 0));
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let c = cost(dx, dy);
                if c < best.1 {
                    best = ((dx, dy), c);
                }
            }
        }
        at = ((at.0 + best.0.0).clamp(0, now.width as isize - 1), (at.1 + best.0.1).clamp(0, now.height as isize - 1));
        path.push(at);
    }
    path
}

/// Tracks a window of `size` (half-width and half-height, as parts of the picture)
/// centred at `centre` in `file` at `from` seconds, forward to `end` and back to
/// `start`, a frame each `1 / fps` seconds. Returns, for each frame, its time and how
/// far the window moved from where it was at `from`, as parts of the picture.
pub fn track_window(file: &Path, start: f32, from: f32, end: f32, fps: f32, centre: [f32; 2], size: [f32; 2]) -> Result<Vec<[f32; 3]>, String> {
    let mut viewer = Viewer::open_within(file, (240, 240)).ok_or_else(|| format!("Could not open {}", file.display()))?;
    let step = 1.0 / fps.clamp(1.0, 30.0);
    let first = ((from - start) / step).floor().max(0.0) as usize;
    let count = (((end - start) / step).ceil() as usize).max(1);
    let (lo, hi) = (first.saturating_sub(900), (first + 900).min(count));
    let mut frames = Vec::new();
    let mut times = Vec::new();
    for i in lo..hi {
        let t = start + i as f32 * step;
        let Some((w, h, rgba)) = viewer.frame_mode(Duration::from_secs_f32(t.max(0.0)), true) else { break };
        frames.push(Grey::from_rgba(w, h, &rgba));
        times.push(t);
    }
    let Some(sample) = frames.first() else { return Err("No pictures could be read from the clip".to_owned()) };
    let (w, h) = (sample.width as f32, sample.height as f32);
    let here = (first - lo).min(frames.len() - 1);
    let at = ((centre[0] * w) as isize, (centre[1] * h) as isize);
    let half = (((size[0] * w) as isize).clamp(4, 24), ((size[1] * h) as isize).clamp(4, 24));
    let ahead = follow(&frames[here..].iter().collect::<Vec<_>>(), at, half, 10);
    let behind = follow(&frames[..=here].iter().rev().collect::<Vec<_>>(), at, half, 10);
    let point = |p: &(isize, isize), t: &f32| [*t, (p.0 - at.0) as f32 / w, (p.1 - at.1) as f32 / h];
    let mut path: Vec<[f32; 3]> = behind.iter().skip(1).zip(times[..here].iter().rev()).map(|(p, t)| point(p, t)).collect();
    path.reverse();
    path.extend(ahead.iter().zip(&times[here..]).map(|(p, t)| point(p, t)));
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moving_square_is_followed() {
        let frame = |x0: usize, y0: usize| {
            let mut luma = vec![20u8; 120 * 80];
            for y in 0..80 {
                for x in 0..120 {
                    luma[y * 120 + x] = ((x * 7 + y * 13) % 40) as u8 + 10;
                }
            }
            for y in y0..y0 + 12 {
                for x in x0..x0 + 12 {
                    luma[y * 120 + x] = if (x - x0) < 6 { 230 } else { 160 };
                }
            }
            Grey { width: 120, height: 80, luma }
        };
        let frames: Vec<Grey> = (0..10).map(|i| frame(30 + i * 3, 20 + i * 2)).collect();
        let path = follow(&frames.iter().collect::<Vec<_>>(), (36, 26), (8, 8), 6);
        assert_eq!(path.len(), 10);
        assert_eq!(path[9], (36 + 27, 26 + 18), "{path:?}");
    }
}
