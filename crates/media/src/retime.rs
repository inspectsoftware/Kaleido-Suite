//! Pictures between two frames, for clips slowed down past their frame rate.

/// How a slowed clip shows the moments between its frames.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Retime {
    /// The nearest frame, held.
    #[default]
    Nearest,
    /// The two frames around the moment, mixed by how near each is.
    Blend,
    /// The two frames moved toward the moment along how things move between them, then
    /// mixed.
    Flow,
}

impl Retime {
    pub const ALL: [Retime; 3] = [Retime::Nearest, Retime::Blend, Retime::Flow];

    pub fn name(self) -> &'static str {
        match self {
            Retime::Nearest => "Nearest frame",
            Retime::Blend => "Blend frames",
            Retime::Flow => "Optical flow",
        }
    }
}

/// `first` and `second` mixed, `toward` of the way to `second`.
pub fn blend(first: &[u8], second: &[u8], toward: f32) -> Vec<u8> {
    first.iter().zip(second).map(|(a, b)| (f32::from(*a) + (f32::from(*b) - f32::from(*a)) * toward).round() as u8).collect()
}

const SHRINK: usize = 4;
const BLOCK: usize = 8;
const REACH: isize = 6;

fn small_grey(rgba: &[u8], width: usize, height: usize) -> (Vec<f32>, usize, usize) {
    let (w, h) = ((width / SHRINK).max(1), (height / SHRINK).max(1));
    let mut grey = vec![0.0; w * h];
    for (y, row) in grey.chunks_exact_mut(w).enumerate() {
        for (x, out) in row.iter_mut().enumerate() {
            let mut sum = 0.0;
            for dy in 0..SHRINK {
                for dx in 0..SHRINK {
                    let (px, py) = ((x * SHRINK + dx).min(width - 1), (y * SHRINK + dy).min(height - 1));
                    let p = &rgba[(py * width + px) * 4..];
                    sum += f32::from(p[0]) + 2.0 * f32::from(p[1]) + f32::from(p[2]);
                }
            }
            *out = sum / (4.0 * (SHRINK * SHRINK) as f32);
        }
    }
    (grey, w, h)
}

/// How far each block of the picture moved from `first` to `second`, in full-size
/// pixels: one vector per `BLOCK × SHRINK` square, cleaned by the median of its
/// neighbours.
fn motion(first: &[u8], second: &[u8], width: usize, height: usize) -> (Vec<[f32; 2]>, usize, usize) {
    let (a, w, h) = small_grey(first, width, height);
    let (b, _, _) = small_grey(second, width, height);
    let read = |g: &[f32], x: isize, y: isize| g[(y.clamp(0, h as isize - 1) as usize) * w + x.clamp(0, w as isize - 1) as usize];
    let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    let mut field = Vec::with_capacity(bw * bh);
    for by in 0..bh {
        for bx in 0..bw {
            let (x0, y0) = ((bx * BLOCK) as isize, (by * BLOCK) as isize);
            let cost = |dx: isize, dy: isize| -> f32 {
                let mut sum = 0.0;
                for y in y0..y0 + BLOCK as isize {
                    for x in x0..x0 + BLOCK as isize {
                        sum += (read(&a, x, y) - read(&b, x + dx, y + dy)).abs();
                    }
                }
                sum + 0.5 * (dx.abs() + dy.abs()) as f32
            };
            let mut best = ((0, 0), cost(0, 0));
            for dy in -REACH..=REACH {
                for dx in -REACH..=REACH {
                    let c = cost(dx, dy);
                    if c < best.1 {
                        best = ((dx, dy), c);
                    }
                }
            }
            field.push([(best.0.0 * SHRINK as isize) as f32, (best.0.1 * SHRINK as isize) as f32]);
        }
    }
    let median = |values: &mut Vec<f32>| {
        values.sort_by(f32::total_cmp);
        values[values.len() / 2]
    };
    let cleaned = (0..bw * bh)
        .map(|i| {
            let (bx, by) = ((i % bw) as isize, (i / bw) as isize);
            let around: Vec<[f32; 2]> = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (bx + dx, by + dy))).filter(|(x, y)| *x >= 0 && *y >= 0 && *x < bw as isize && *y < bh as isize).map(|(x, y)| field[y as usize * bw + x as usize]).collect();
            [median(&mut around.iter().map(|v| v[0]).collect()), median(&mut around.iter().map(|v| v[1]).collect())]
        })
        .collect();
    (cleaned, bw, bh)
}

/// The picture `toward` of the way from `first` to `second` (both `width` × `height`
/// RGBA): each moved along the motion between them to that moment, then mixed.
pub fn flow(first: &[u8], second: &[u8], width: usize, height: usize, toward: f32) -> Vec<u8> {
    let (field, bw, bh) = motion(first, second, width, height);
    let span = (BLOCK * SHRINK) as f32;
    let vector = |x: f32, y: f32| {
        let (fx, fy) = ((x / span - 0.5).clamp(0.0, (bw - 1) as f32), (y / span - 0.5).clamp(0.0, (bh - 1) as f32));
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(bw - 1), (y0 + 1).min(bh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: usize, y: usize| field[y * bw + x];
        let mix = |a: [f32; 2], b: [f32; 2], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        mix(mix(at(x0, y0), at(x1, y0), tx), mix(at(x0, y1), at(x1, y1), tx), ty)
    };
    let sample = |rgba: &[u8], x: f32, y: f32, k: usize| {
        let (x, y) = (x.clamp(0.0, (width - 1) as f32), y.clamp(0.0, (height - 1) as f32));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let p = |x: usize, y: usize| f32::from(rgba[(y * width + x) * 4 + k]);
        let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * tx;
        let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * tx;
        top + (bottom - top) * ty
    };
    let mut out = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let [vx, vy] = vector(x as f32, y as f32);
            let (fx, fy) = (x as f32 - vx * toward, y as f32 - vy * toward);
            let (sx, sy) = (x as f32 + vx * (1.0 - toward), y as f32 + vy * (1.0 - toward));
            for k in 0..4 {
                let v = sample(first, fx, fy, k) * (1.0 - toward) + sample(second, sx, sy, k) * toward;
                out[(y * width + x) * 4 + k] = v.round() as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square_at(left: usize) -> Vec<u8> {
        let (w, h) = (128, 64);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let inside = (left..left + 24).contains(&x) && (20..44).contains(&y);
                let v = if inside { 230 } else { 30 + ((x / 5 + y / 7) % 3) as u8 * 10 };
                rgba.extend([v, v, v, 255]);
            }
        }
        rgba
    }

    #[test]
    fn flow_puts_a_moving_square_halfway_instead_of_doubling_it() {
        let (a, b) = (square_at(40), square_at(56));
        let mixed = blend(&a, &b, 0.5);
        let flowed = flow(&a, &b, 128, 64, 0.5);
        let at = |rgba: &[u8], x: usize| rgba[(32 * 128 + x) * 4];
        assert!(at(&mixed, 42) > 100 && at(&mixed, 42) < 160, "blending leaves a ghost: {}", at(&mixed, 42));
        assert!(at(&flowed, 50) > 200 && at(&flowed, 70) > 200, "the square sits from 48 to 72");
        assert!(at(&flowed, 42) < 80 && at(&flowed, 76) < 80, "with nothing left behind: {} {}", at(&flowed, 42), at(&flowed, 76));
    }
}
