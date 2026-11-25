//! Movement over time: a layer's keyframes, and the transitions between two clips.
use crate::fx::Transform;

/// How a keyframe's values travel to the next one's.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Ease {
    Linear,
    /// Slow out of the keyframe and slow into the next.
    #[default]
    Smooth,
}

/// A layer's transform at `at` seconds of its source.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key {
    pub at: f32,
    pub transform: Transform,
    pub ease: Ease,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The transform at `at` seconds of the source: `base` without keyframes, the first or
/// last key's before or after them, and between two keys a mix of both, eased as the
/// earlier one says. `keys` are in time order.
pub fn transform_at(base: Transform, keys: &[Key], at: f32) -> Transform {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return base };
    if at <= first.at {
        return first.transform;
    }
    if at >= last.at {
        return last.transform;
    }
    let next = keys.iter().position(|k| k.at > at).unwrap_or(keys.len() - 1);
    let (a, b) = (&keys[next - 1], &keys[next]);
    let span = (b.at - a.at).max(1e-6);
    let mut t = ((at - a.at) / span).clamp(0.0, 1.0);
    if a.ease == Ease::Smooth {
        t = t * t * (3.0 - 2.0 * t);
    }
    let (from, to) = (a.transform, b.transform);
    Transform {
        x: lerp(from.x, to.x, t),
        y: lerp(from.y, to.y, t),
        scale: lerp(from.scale, to.scale, t),
        rotation: lerp(from.rotation, to.rotation, t),
        opacity: lerp(from.opacity, to.opacity, t),
        blend: from.blend,
    }
}

/// How a clip's speed changes across it. Each curve is scaled so the clip plays as
/// much of its source as it would at a steady speed: it only moves time around within
/// the clip.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum SpeedCurve {
    /// Slow at the start, fast at the end.
    RampUp,
    /// Fast at the start, slow at the end.
    RampDown,
    /// Slow at both ends, fast in the middle.
    Montage,
    /// Fast at both ends, slow in the middle.
    Hero,
    /// Like Hero, slower still in the middle.
    Bullet,
}

impl SpeedCurve {
    pub const ALL: [SpeedCurve; 5] = [SpeedCurve::RampUp, SpeedCurve::RampDown, SpeedCurve::Montage, SpeedCurve::Hero, SpeedCurve::Bullet];

    pub fn name(self) -> &'static str {
        match self {
            SpeedCurve::RampUp => "Ramp up",
            SpeedCurve::RampDown => "Ramp down",
            SpeedCurve::Montage => "Montage",
            SpeedCurve::Hero => "Hero",
            SpeedCurve::Bullet => "Bullet",
        }
    }

    /// The speed `a + b·u` or `a + b·sin(πu)`, `u` from 0 to 1 across the clip, as `(a, b, bump)`.
    fn shape(self) -> (f32, f32, bool) {
        match self {
            SpeedCurve::RampUp => (0.25, 1.5, false),
            SpeedCurve::RampDown => (1.75, -1.5, false),
            SpeedCurve::Montage => (0.3634, 1.0, true),
            SpeedCurve::Hero => (1.7639, -1.2, true),
            SpeedCurve::Bullet => (1.9549, -1.5, true),
        }
    }

    /// How much of the clip's source has played `u` of the way through it, from 0 to 1:
    /// the speed's integral up to `u` over its integral across the whole clip.
    pub fn progress(self, u: f32) -> f32 {
        use std::f32::consts::PI;
        let (a, b, bump) = self.shape();
        let area = |u: f32| if bump { a * u + b / PI * (1.0 - (PI * u).cos()) } else { a * u + b * u * u / 2.0 };
        (area(u.clamp(0.0, 1.0)) / area(1.0)).clamp(0.0, 1.0)
    }
}

/// How far into its source a clip is `local` seconds into it: at `speed` times (zero
/// holds its first frame), backwards when `reverse`, shaped by `curve`.
pub fn source_offset(local: f32, duration: f32, speed: f32, reverse: bool, curve: Option<SpeedCurve>) -> f32 {
    let span = duration * speed;
    let played = match curve {
        Some(curve) if duration > 0.0 => curve.progress(local / duration) * span,
        _ => local * speed,
    };
    if reverse { (span - played - 0.001).max(0.0) } else { played }
}

/// How one clip gives way to the next on its track.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TransitionKind {
    /// The next clip shows through more and more.
    Dissolve,
    /// The first clip fades out to the background, then the next fades in.
    FadeThrough,
    /// The next clip is uncovered from the left edge to the right.
    Wipe,
    /// The next clip pushes the first out to the left.
    Slide,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 4] = [TransitionKind::Dissolve, TransitionKind::FadeThrough, TransitionKind::Wipe, TransitionKind::Slide];

    pub fn name(self) -> &'static str {
        match self {
            TransitionKind::Dissolve => "Dissolve",
            TransitionKind::FadeThrough => "Fade through",
            TransitionKind::Wipe => "Wipe",
            TransitionKind::Slide => "Slide",
        }
    }

    /// How the outgoing and the incoming clip are drawn `progress` (0 to 1) of the way
    /// through.
    pub fn shapes(self, progress: f32) -> (Shape, Shape) {
        let p = progress.clamp(0.0, 1.0);
        let whole = Shape::default();
        match self {
            TransitionKind::Dissolve => (whole, Shape { opacity: p, ..whole }),
            TransitionKind::FadeThrough => (Shape { opacity: (1.0 - 2.0 * p).max(0.0), ..whole }, Shape { opacity: (2.0 * p - 1.0).max(0.0), ..whole }),
            TransitionKind::Wipe => (whole, Shape { crop: [0.0, 0.0, p, 1.0], ..whole }),
            TransitionKind::Slide => (Shape { shift: -p, ..whole }, Shape { shift: 1.0 - p, ..whole }),
        }
    }
}

/// What a transition does to one clip: its opacity, a move across in canvas widths, and
/// the part of the canvas it may draw on (left, top, right, bottom, from 0 to 1).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub opacity: f32,
    pub shift: f32,
    pub crop: [f32; 4],
}

impl Default for Shape {
    fn default() -> Self {
        Self { opacity: 1.0, shift: 0.0, crop: [0.0, 0.0, 1.0, 1.0] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_mixed_and_eased_between() {
        let at = |x: f32| Transform { x, ..Transform::default() };
        let keys = [Key { at: 1.0, transform: at(0.0), ease: Ease::Linear }, Key { at: 3.0, transform: at(1.0), ease: Ease::Smooth }, Key { at: 5.0, transform: at(0.0), ease: Ease::Smooth }];
        assert_eq!(transform_at(Transform::default(), &[], 2.0), Transform::default());
        assert_eq!(transform_at(Transform::default(), &keys, 0.0).x, 0.0);
        assert_eq!(transform_at(Transform::default(), &keys, 2.0).x, 0.5);
        assert!((transform_at(Transform::default(), &keys, 3.5).x - 0.84375).abs() < 1e-5);
        assert_eq!(transform_at(Transform::default(), &keys, 9.0).x, 0.0);
    }

    #[test]
    fn speed_reverse_and_curves_move_through_the_source() {
        assert_eq!(source_offset(2.0, 4.0, 2.0, false, None), 4.0);
        assert!((source_offset(1.0, 4.0, 0.5, true, None) - 1.5).abs() < 0.002, "backwards, a hair inside the part it plays");
        assert_eq!(source_offset(3.0, 4.0, 0.0, false, None), 0.0);
        for curve in SpeedCurve::ALL {
            assert!((curve.progress(1.0) - 1.0).abs() < 1e-5 && curve.progress(0.0) == 0.0, "{curve:?}");
            assert!((0..=10).map(|i| curve.progress(i as f32 / 10.0)).collect::<Vec<_>>().windows(2).all(|w| w[1] > w[0]), "{curve:?} always moves forward");
        }
        assert!(SpeedCurve::RampUp.progress(0.5) < 0.5 && SpeedCurve::RampDown.progress(0.5) > 0.5);
        assert!((source_offset(4.0, 4.0, 1.5, false, Some(SpeedCurve::Hero)) - 6.0).abs() < 1e-4, "a curve plays the same source as a steady speed");
    }

    #[test]
    fn a_transition_hands_over_from_one_clip_to_the_next() {
        let (out, into) = TransitionKind::FadeThrough.shapes(0.25);
        assert_eq!((out.opacity, into.opacity), (0.5, 0.0));
        let (out, into) = TransitionKind::Slide.shapes(0.5);
        assert_eq!((out.shift, into.shift), (-0.5, 0.5));
        assert_eq!(TransitionKind::Wipe.shapes(0.3).1.crop, [0.0, 0.0, 0.3, 1.0]);
    }
}
