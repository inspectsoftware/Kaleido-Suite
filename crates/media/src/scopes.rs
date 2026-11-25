//! Scopes: how bright, how coloured and how spread out a picture is, drawn as pictures of
//! their own: a luma waveform, a vectorscope and an RGB histogram.

pub type Picture = (usize, usize, Vec<u8>);

fn luma(p: &[u8]) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// Brightens `counts` into a picture: the more pixels landed on a dot, the brighter it
/// is, on a curve so a few still show.
fn glow(counts: &[u32], w: usize, h: usize, tint: impl Fn(usize) -> [u8; 3]) -> Picture {
    let most = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
    let rgba = counts
        .iter()
        .enumerate()
        .flat_map(|(i, n)| {
            let level = if *n == 0 { 0.0 } else { ((*n as f32).ln_1p() / most.ln_1p()).clamp(0.15, 1.0) };
            let [r, g, b] = tint(i);
            [(r as f32 * level) as u8, (g as f32 * level) as u8, (b as f32 * level) as u8, 255]
        })
        .collect();
    (w, h, rgba)
}

/// Luma down the picture's width: each column of the scope is a column of the picture,
/// each row a brightness, black at the bottom.
pub fn waveform(rgba: &[u8], width: usize, height: usize) -> Picture {
    let (w, h) = (256, 128);
    let mut counts = vec![0u32; w * h];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            let level = (luma(&rgba[i..i + 3]) / 255.0 * (h - 1) as f32) as usize;
            let row = (h - 1 - level.min(h - 1)) * w;
            let first = x * w / width.max(1);
            for column in first..((x + 1) * w / width.max(1)).max(first + 1).min(w) {
                counts[row + column] += 1;
            }
        }
    }
    glow(&counts, w, h, |_| [235, 235, 235])
}

/// Colour around a circle: grey at the middle, the more saturated the farther out,
/// red towards the top left as on broadcast scopes.
pub fn vectorscope(rgba: &[u8]) -> Picture {
    let size = 128;
    let mut counts = vec![0u32; size * size];
    for p in rgba.chunks_exact(4) {
        let y = luma(p) / 255.0;
        let cb = (p[2] as f32 / 255.0 - y) / 1.8556;
        let cr = (p[0] as f32 / 255.0 - y) / 1.5748;
        let x = ((cb + 0.5) * (size - 1) as f32).round().clamp(0.0, (size - 1) as f32) as usize;
        let row = ((0.5 - cr) * (size - 1) as f32).round().clamp(0.0, (size - 1) as f32) as usize;
        counts[row * size + x] += 1;
    }
    glow(&counts, size, size, |_| [220, 220, 220])
}

/// How many pixels have each level of red, green and blue, drawn over one another.
pub fn histogram(rgba: &[u8]) -> Picture {
    let (w, h) = (256, 64);
    let mut bins = [[0u32; 256]; 3];
    for p in rgba.chunks_exact(4) {
        for c in 0..3 {
            bins[c][p[c] as usize] += 1;
        }
    }
    let most = bins.iter().flat_map(|b| b.iter()).copied().max().unwrap_or(1).max(1) as f32;
    let mut out = vec![0u8; w * h * 4];
    for x in 0..w {
        for (c, bin) in bins.iter().enumerate() {
            let tall = ((bin[x] as f32 / most).sqrt() * h as f32) as usize;
            for y in h - tall.min(h)..h {
                out[(y * w + x) * 4 + c] = 200;
            }
        }
        for y in 0..h {
            out[(y * w + x) * 4 + 3] = 255;
        }
    }
    (w, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_show_where_the_picture_s_levels_and_colours_are() {
        let (width, height) = (64, 32);
        let picture: Vec<u8> = (0..width * height).flat_map(|i| if i % width < width / 2 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let (w, h, wave) = waveform(&picture, width, height);
        let at = |x: usize, y: usize| wave[(y * w + x) * 4];
        assert!(at(10, h - 1) > 0 && at(10, 0) == 0, "the black half sits at the bottom");
        assert!(at(200, 0) > 0 && at(200, h - 1) == 0, "the white half at the top");

        let red: Vec<u8> = [255, 0, 0, 255].repeat(100);
        let (size, _, scope) = vectorscope(&red);
        let lit: Vec<(usize, usize)> = (0..size * size).filter(|i| scope[i * 4] > 0).map(|i| (i % size, i / size)).collect();
        assert_eq!(lit.len(), 1);
        assert!(lit[0].0 < size / 2 && lit[0].1 < size / 2, "red lands top left: {lit:?}");

        let (w, h, bars) = histogram(&red);
        assert!(bars[((h - 1) * w + 255) * 4] > 0 && bars[((h - 1) * w + 255) * 4 + 1] == 0);
    }
}
