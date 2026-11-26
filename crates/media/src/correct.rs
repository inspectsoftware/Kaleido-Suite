//! A photographer's corrections of a picture, worked out on the processor: its shape
//! (crop, straighten, perspective and lens), its haze and local contrast, and spots
//! mended from elsewhere in it; and a grade that sets its levels and white balance.
use crate::fx::ColorGrade;

/// A spot mended from another part of the picture: `at` and `from` from 0 to 1 across
/// and down the corrected picture, `radius` as a share of its width. A healed spot
/// takes on the colour around it; a cloned one is copied as it is.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Spot {
    pub at: [f32; 2],
    pub from: [f32; 2],
    pub radius: f32,
    pub heal: bool,
}

/// The corrections of a clip's picture, before its effects.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Correction {
    /// The part kept: left, top, right and bottom, from 0 to 1.
    pub crop: [f32; 4],
    /// Degrees turned clockwise, the picture enlarged so no corner is empty.
    pub straighten: f32,
    /// From -1 to 1: lines that lean together upward (above 0) or downward made upright.
    pub vertical: f32,
    /// From -1 to 1: the same across.
    pub horizontal: f32,
    /// From -1 to 1: barrel distortion taken out above 0, pincushion below.
    pub lens: f32,
    /// From -1 to 1: local contrast in the middle tones.
    pub clarity: f32,
    /// From 0 to 1: haze taken away.
    pub dehaze: f32,
    pub spots: Vec<Spot>,
}

impl Default for Correction {
    fn default() -> Self {
        Self { crop: [0.0, 0.0, 1.0, 1.0], straighten: 0.0, vertical: 0.0, horizontal: 0.0, lens: 0.0, clarity: 0.0, dehaze: 0.0, spots: Vec::new() }
    }
}

const SMALL: f32 = 1e-4;

impl Correction {
    pub fn is_neutral(&self) -> bool {
        !self.reshapes() && self.clarity.abs() < SMALL && self.dehaze < SMALL && self.spots.is_empty()
    }

    fn reshapes(&self) -> bool {
        self.crop != [0.0, 0.0, 1.0, 1.0] || [self.straighten, self.vertical, self.horizontal, self.lens].iter().any(|v| v.abs() >= SMALL)
    }

    fn kept(&self) -> [f32; 4] {
        let [l, t, r, b] = self.crop.map(|v| v.clamp(0.0, 1.0));
        let (l, r) = (l.min(r - 0.05).max(0.0), r.max(l + 0.05).min(1.0));
        let (t, b) = (t.min(b - 0.05).max(0.0), b.max(t + 0.05).min(1.0));
        [l, t, r, b]
    }

    /// The size of a `width` × `height` picture once cropped.
    pub fn shaped_size(&self, width: usize, height: usize) -> (usize, usize) {
        let [l, t, r, b] = self.kept();
        (((width as f32 * (r - l)).round() as usize).max(1), ((height as f32 * (b - t)).round() as usize).max(1))
    }

    /// The corrected picture of `rgba`, `width` × `height`, and its size.
    pub fn apply(&self, width: usize, height: usize, rgba: &[u8]) -> (usize, usize, Vec<u8>) {
        if width == 0 || height == 0 || rgba.len() < width * height * 4 {
            return (width, height, rgba.to_vec());
        }
        let (w, h, mut out) = if self.reshapes() { self.reshape(width, height, rgba) } else { (width, height, rgba.to_vec()) };
        if self.dehaze >= SMALL {
            dehaze(&mut out, w, h, self.dehaze.min(1.0));
        }
        if self.clarity.abs() >= SMALL {
            clarity(&mut out, w, h, self.clarity.clamp(-1.0, 1.0));
        }
        for spot in &self.spots {
            mend(&mut out, w, h, spot);
        }
        (w, h, out)
    }

    fn reshape(&self, width: usize, height: usize, rgba: &[u8]) -> (usize, usize, Vec<u8>) {
        let [l, t, r, b] = self.kept();
        let (ow, oh) = self.shaped_size(width, height);
        let (fw, fh) = (width as f32, height as f32);
        let turn = self.straighten.clamp(-45.0, 45.0).to_radians();
        let (sin, cos) = turn.sin_cos();
        let long = (ow as f32 / oh as f32).max(oh as f32 / ow as f32);
        let cover = cos.abs() + sin.abs() * long;
        let centre = (fw * (l + r) / 2.0, fh * (t + b) / 2.0);
        let (kv, kh, lens) = (self.vertical.clamp(-1.0, 1.0) * 0.4, self.horizontal.clamp(-1.0, 1.0) * 0.4, self.lens.clamp(-1.0, 1.0) * 0.25);
        let mut out = vec![0u8; ow * oh * 4];
        for y in 0..oh {
            for x in 0..ow {
                let (px, py) = (x as f32 + 0.5 - ow as f32 / 2.0, y as f32 + 0.5 - oh as f32 / 2.0);
                let (rx, ry) = ((px * cos - py * sin) / cover, (px * sin + py * cos) / cover);
                let (nx, ny) = ((centre.0 + rx) / fw * 2.0 - 1.0, (centre.1 + ry) / fh * 2.0 - 1.0);
                let (kx, ky) = (nx * (1.0 + kv * ny) / (1.0 + kv.abs()), ny * (1.0 + kh * nx) / (1.0 + kh.abs()));
                let r2 = (kx * kx + ky * ky) / 2.0;
                let bend = (1.0 + lens * r2) / (1.0 + lens.max(0.0));
                let (sx, sy) = ((kx * bend + 1.0) / 2.0 * fw - 0.5, (ky * bend + 1.0) / 2.0 * fh - 0.5);
                out[(y * ow + x) * 4..][..4].copy_from_slice(&sample(rgba, width, height, sx, sy));
            }
        }
        (ow, oh, out)
    }
}

fn sample(rgba: &[u8], w: usize, h: usize, x: f32, y: f32) -> [u8; 4] {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize, k: usize| f32::from(rgba[(y * w + x) * 4 + k]);
    std::array::from_fn(|k| {
        let top = at(x0, y0, k) * (1.0 - fx) + at(x1, y0, k) * fx;
        let bottom = at(x0, y1, k) * (1.0 - fx) + at(x1, y1, k) * fx;
        (top * (1.0 - fy) + bottom * fy).round() as u8
    })
}

fn box_mean(values: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut sums = vec![0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0f64;
        for x in 0..w {
            row += f64::from(values[y * w + x]);
            sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + row;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(radius), (y + radius + 1).min(h));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(radius), (x + radius + 1).min(w));
            let total = sums[y1 * (w + 1) + x1] - sums[y0 * (w + 1) + x1] - sums[y1 * (w + 1) + x0] + sums[y0 * (w + 1) + x0];
            out[y * w + x] = (total / ((x1 - x0) * (y1 - y0)) as f64) as f32;
        }
    }
    out
}

fn channel(rgba: &[u8], k: usize) -> Vec<f32> {
    rgba.chunks_exact(4).map(|p| f32::from(p[k]) / 255.0).collect()
}

fn dehaze(rgba: &mut [u8], w: usize, h: usize, amount: f32) {
    let darkest: Vec<f32> = rgba.chunks_exact(4).map(|p| f32::from(p[0].min(p[1]).min(p[2])) / 255.0).collect();
    let haze = box_mean(&darkest, w, h, (w.max(h) / 60).max(1));
    let air = haze.iter().copied().fold(0.0f32, f32::max).max(0.85);
    for (pixel, haze) in rgba.chunks_exact_mut(4).zip(haze) {
        let through = (1.0 - amount * 0.9 * haze / air).max(0.25);
        for v in &mut pixel[..3] {
            let c = f32::from(*v) / 255.0;
            *v = (((c - air) / through + air).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

fn clarity(rgba: &mut [u8], w: usize, h: usize, amount: f32) {
    let radius = (w.max(h) / 40).max(1);
    let around: Vec<Vec<f32>> = (0..3).map(|k| box_mean(&channel(rgba, k), w, h, radius)).collect();
    for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        let c: [f32; 3] = std::array::from_fn(|k| f32::from(pixel[k]) / 255.0);
        let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let middle = 1.0 - (2.0 * luma - 1.0).powi(2);
        for k in 0..3 {
            let lifted = c[k] + (c[k] - around[k][i]) * amount * 1.5 * middle;
            pixel[k] = (lifted.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

fn ring_mean(rgba: &[u8], w: usize, h: usize, centre: (f32, f32), radius: f32) -> [f32; 3] {
    let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
    let outer = radius * 1.4;
    let (x0, x1) = (((centre.0 - outer).floor().max(0.0)) as usize, ((centre.0 + outer).ceil() as usize).min(w));
    let (y0, y1) = (((centre.1 - outer).floor().max(0.0)) as usize, ((centre.1 + outer).ceil() as usize).min(h));
    for y in y0..y1 {
        for x in x0..x1 {
            let d = ((x as f32 + 0.5 - centre.0).powi(2) + (y as f32 + 0.5 - centre.1).powi(2)).sqrt();
            if d >= radius && d < outer {
                let p = &rgba[(y * w + x) * 4..][..3];
                (0..3).for_each(|k| sum[k] += f32::from(p[k]));
                n += 1.0;
            }
        }
    }
    if n > 0.0 { sum.map(|s| s / n) } else { [0.0; 3] }
}

fn mend(rgba: &mut [u8], w: usize, h: usize, spot: &Spot) {
    let radius = (spot.radius * w as f32).max(1.0);
    let at = (spot.at[0] * w as f32, spot.at[1] * h as f32);
    let from = (spot.from[0] * w as f32, spot.from[1] * h as f32);
    let source = rgba.to_vec();
    let shift = if spot.heal {
        let (here, there) = (ring_mean(&source, w, h, at, radius), ring_mean(&source, w, h, from, radius));
        std::array::from_fn(|k| here[k] - there[k])
    } else {
        [0.0; 3]
    };
    let (x0, x1) = (((at.0 - radius).floor().max(0.0)) as usize, ((at.0 + radius).ceil() as usize).min(w));
    let (y0, y1) = (((at.1 - radius).floor().max(0.0)) as usize, ((at.1 + radius).ceil() as usize).min(h));
    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = (x as f32 + 0.5 - at.0, y as f32 + 0.5 - at.1);
            let d = (dx * dx + dy * dy).sqrt() / radius;
            if d >= 1.0 {
                continue;
            }
            let weight = ((1.0 - d) / 0.35).min(1.0);
            let taken = sample(&source, w, h, from.0 + dx - 0.5, from.1 + dy - 0.5);
            let pixel = &mut rgba[(y * w + x) * 4..][..3];
            for k in 0..3 {
                let mended = (f32::from(taken[k]) + shift[k]).clamp(0.0, 255.0);
                pixel[k] = (f32::from(pixel[k]) * (1.0 - weight) + mended * weight).round() as u8;
            }
        }
    }
}

/// `grade` changed so that `rgba`, drawn with it, has its darkest and lightest
/// hundredths near black and white, its middle at middle grey, and its greys
/// neutral. Pure black, as a letterbox is, is not counted.
pub fn auto_grade(rgba: &[u8], grade: ColorGrade) -> ColorGrade {
    let mut lumas: Vec<f32> = Vec::new();
    let (mut red, mut blue) = (0.0f64, 0.0f64);
    for p in rgba.chunks_exact(4).filter(|p| p[0] | p[1] | p[2] != 0) {
        let c = [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0);
        lumas.push(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]);
        red += f64::from(c[0]);
        blue += f64::from(c[2]);
    }
    if lumas.len() < 16 {
        return grade;
    }
    lumas.sort_by(f32::total_cmp);
    let at = |share: f32| lumas[((lumas.len() - 1) as f32 * share) as usize];
    let (low, high) = (at(0.01), at(0.99));
    let stretch = (0.96 / (high - low).max(0.05)).clamp(0.5, 2.5);
    let middle = (low + high) / 2.0;
    let (red, blue) = (red as f32, blue as f32);
    let warmth = if red + blue > 1e-3 { (blue - red) / (0.18 * (red + blue)) } else { 0.0 };
    ColorGrade {
        contrast: ((1.0 + grade.contrast) * stretch - 1.0).clamp(-1.0, 1.0),
        brightness: (grade.brightness - (middle - 0.5) * stretch * 2.0).clamp(-1.0, 1.0),
        temperature: (grade.temperature + warmth).clamp(-1.0, 1.0),
        saturation: grade.saturation.max(0.1),
        ..grade
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, at: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        let at = &at;
        (0..h).flat_map(|y| (0..w).flat_map(move |x| at(x, y))).collect()
    }

    #[test]
    fn a_crop_keeps_its_part_at_its_size() {
        let left_red = picture(40, 20, |x, _| if x < 20 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
        let kept = Correction { crop: [0.0, 0.0, 0.5, 1.0], ..Correction::default() };
        let (w, h, out) = kept.apply(40, 20, &left_red);
        assert_eq!((w, h), (20, 20));
        assert!(out.chunks_exact(4).all(|p| p[0] > 200 && p[2] < 60), "only the red half is kept");
        assert!(Correction::default().is_neutral());
        assert_eq!(Correction::default().apply(40, 20, &left_red).2, left_red, "no correction changes nothing");
    }

    #[test]
    fn straightening_fills_every_corner() {
        let grey = picture(60, 40, |_, _| [128, 128, 128, 255]);
        let (w, h, out) = Correction { straighten: 10.0, ..Correction::default() }.apply(60, 40, &grey);
        assert_eq!((w, h), (60, 40));
        assert!(out.chunks_exact(4).all(|p| p[0] > 120), "the turned picture is enlarged so no corner shows the edge");
        let (_, _, keystoned) = Correction { vertical: 0.8, lens: 0.6, ..Correction::default() }.apply(60, 40, &grey);
        assert!(keystoned.chunks_exact(4).all(|p| p[0] > 120));
    }

    #[test]
    fn a_healed_spot_takes_the_colour_around_it_and_a_clone_copies() {
        let mut dotted = picture(40, 40, |_, _| [100, 100, 100, 255]);
        dotted[(20 * 40 + 20) * 4..][..3].copy_from_slice(&[250, 0, 0]);
        let heal = Spot { at: [0.5125, 0.5125], from: [0.2, 0.2], radius: 0.08, heal: true };
        let (_, _, out) = Correction { spots: vec![heal], ..Correction::default() }.apply(40, 40, &dotted);
        assert!(out[(20 * 40 + 20) * 4..][..3].iter().all(|v| v.abs_diff(100) < 6), "the red dot is gone: {:?}", &out[(20 * 40 + 20) * 4..][..3]);
        let halves = picture(40, 40, |x, _| if x < 20 { [0, 200, 0, 255] } else { [0, 0, 0, 255] });
        let clone = Spot { at: [0.75, 0.5], from: [0.25, 0.5], radius: 0.1, heal: false };
        let (_, _, out) = Correction { spots: vec![clone], ..Correction::default() }.apply(40, 40, &halves);
        assert_eq!(out[(20 * 40 + 30) * 4 + 1], 200, "the clone brings the green over");
    }

    #[test]
    fn clarity_and_dehaze_push_away_from_the_flat_and_hazy() {
        let soft = picture(40, 40, |x, _| { let v = 110 + (x as u8 % 8) * 4; [v, v, v, 255] });
        let (_, _, crisp) = Correction { clarity: 1.0, ..Correction::default() }.apply(40, 40, &soft);
        let spread = |p: &[u8]| { let g: Vec<u8> = p.chunks_exact(4).map(|c| c[1]).collect(); g.iter().max().unwrap() - g.iter().min().unwrap() };
        assert!(spread(&crisp) > spread(&soft), "local contrast grows");
        let hazy = picture(40, 40, |x, _| [180, 185 + (x % 3) as u8, 190, 255]);
        let (_, _, clear) = Correction { dehaze: 1.0, ..Correction::default() }.apply(40, 40, &hazy);
        assert!(clear[0] < 150, "the milky veil is taken down: {}", clear[0]);
    }

    #[test]
    fn auto_grade_stretches_a_flat_picture_and_cools_a_warm_one() {
        let flat = picture(32, 32, |x, _| { let v = 90 + x as u8 * 2; [v + 30, v, v - 20, 255] });
        let graded = auto_grade(&flat, ColorGrade::default());
        assert!(graded.contrast > 0.3, "a flat picture gets contrast: {}", graded.contrast);
        assert!(graded.temperature < -0.1, "a warm cast is cooled: {}", graded.temperature);
    }
}
