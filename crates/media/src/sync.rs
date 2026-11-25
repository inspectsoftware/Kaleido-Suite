//! Lining up two recordings of the same moment by their sound.

/// How many steps later the same sound comes in `other` than in `first`, both loudness
/// envelopes (a hundred steps a second, as `mix::peaks` gives), within `reach` steps
/// either way: the lag at which the two, each less its mean, agree the most. None when
/// either is silent.
pub fn lag(first: &[f32], other: &[f32], reach: usize) -> Option<isize> {
    let centred = |values: &[f32]| {
        let mean = values.iter().sum::<f32>() / values.len().max(1) as f32;
        values.iter().map(|v| v - mean).collect::<Vec<f32>>()
    };
    let (a, b) = (centred(first), centred(other));
    if a.iter().all(|v| v.abs() < 1e-6) || b.iter().all(|v| v.abs() < 1e-6) {
        return None;
    }
    let reach = reach as isize;
    (-reach..=reach)
        .map(|lag| {
            let score: f32 = a.iter().enumerate().filter_map(|(i, x)| Some(x * b.get(usize::try_from(i as isize + lag).ok()?)?)).sum();
            (lag, score)
        })
        .max_by(|x, y| x.1.total_cmp(&y.1))
        .filter(|(_, score)| *score > 0.0)
        .map(|(lag, _)| lag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_claps_heard_later_are_found_later() {
        let claps: Vec<f32> = (0..600).map(|i| if [50, 170, 260, 400].contains(&i) { 1.0 } else { 0.02 }).collect();
        let later: Vec<f32> = std::iter::repeat_n(0.02, 37).chain(claps.iter().copied()).collect();
        assert_eq!(lag(&claps, &later, 100), Some(37));
        assert_eq!(lag(&later, &claps, 100), Some(-37));
        assert_eq!(lag(&claps, &[0.0; 600], 100), None);
    }
}
