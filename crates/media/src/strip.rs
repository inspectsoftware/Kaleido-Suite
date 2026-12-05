//! A video's filmstrip: small pictures of it at even steps, for the frames on its clips.
use crate::export::Pictures;
use std::{path::Path, time::Duration};

/// How many seconds apart a filmstrip's pictures are for a video `len_secs` long: four
/// a second for short videos, one every four seconds at most for long ones.
pub fn strip_step(len_secs: f32) -> f32 {
    (len_secs / 400.0).clamp(0.25, 4.0)
}

/// Decodes `count` pictures of `file`, `every` seconds apart from its start and each no
/// larger than `most`, and hands each to `each` as it comes with its number: width,
/// height and RGBA pixels. Stops when `each` returns false or the file gives no more.
pub fn filmstrip(file: &Path, every: f32, count: usize, most: (u32, u32), mut each: impl FnMut(usize, (usize, usize, Vec<u8>)) -> bool) {
    let Some(mut pictures) = Pictures::open(file, most) else { return };
    for i in 0..count {
        let Some(picture) = pictures.frame_mode(Duration::from_secs_f32(i as f32 * every), false) else { return };
        if !each(i, picture) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_steps_four_times_a_second_up_to_once_every_four_seconds() {
        assert_eq!(strip_step(10.0), 0.25);
        assert_eq!(strip_step(1000.0), 2.5);
        assert_eq!(strip_step(3600.0), 4.0);
    }
}
