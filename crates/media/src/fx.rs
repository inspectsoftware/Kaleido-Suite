//! Suite image loading, color correction, visual effects, scaling, and text
//! compositing. Shared between live preview and final export so what you see
//! matches what is exported.
use std::path::Path;
use windows::{
    Win32::{
        Foundation::{GENERIC_READ, RECT},
        Graphics::{
            Gdi::{
                BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
                CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER,
                DT_EDITCONTROL, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW,
                FF_DONTCARE, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
                TRANSPARENT,
            },
            Imaging::*,
        },
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::{HSTRING, Interface, Result},
};

/// Non-destructive per-clip color correction parameters.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ColorGrade {
    /// -1.0 to 1.0 (0.0 = neutral).
    pub brightness: f32,
    /// -1.0 to 1.0 (0.0 = neutral).
    pub contrast: f32,
    /// -1.0 to 1.0 (0.0 = neutral, -1.0 = grayscale, +1.0 = double saturation).
    pub saturation: f32,
    /// -1.0 (cool/blue) to 1.0 (warm/amber).
    pub temperature: f32,
    /// -2.0 to 2.0 EV stops (0.0 = neutral).
    pub exposure: f32,
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 0.0, saturation: 0.0, temperature: 0.0, exposure: 0.0 }
    }
}

impl ColorGrade {
    pub fn is_neutral(&self) -> bool {
        self.brightness.abs() < 1e-4
            && self.contrast.abs() < 1e-4
            && self.saturation.abs() < 1e-4
            && self.temperature.abs() < 1e-4
            && self.exposure.abs() < 1e-4
    }
}

/// Lift, gamma and gain as the colour wheels set them: each pushes red, green and blue
/// (0 leaves a channel be), lift most in the shadows, gamma in the middle tones and
/// gain in the highlights.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Wheels {
    pub lift: [f32; 3],
    pub gamma: [f32; 3],
    pub gain: [f32; 3],
}

impl Wheels {
    pub fn is_neutral(&self) -> bool {
        [self.lift, self.gamma, self.gain].iter().flatten().all(|v| v.abs() < 1e-4)
    }

    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| {
            let lifted = c[i] + self.lift[i] * (1.0 - c[i]);
            (lifted * (1.0 + self.gain[i])).clamp(0.0, 1.0).powf(2f32.powf(-self.gamma[i]))
        })
    }
}

/// A tone curve through points from 0 to 1, smooth and never overshooting them; it
/// starts at black and ends at white unless a point is put there. No points is the
/// straight line.
#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Curve(pub Vec<[f32; 2]>);

impl Curve {
    pub fn is_straight(&self) -> bool {
        self.0.iter().all(|[x, y]| (x - y).abs() < 1e-4)
    }

    /// The points the curve runs through, ends included, in order and one to an input.
    pub fn knots(&self) -> Vec<[f32; 2]> {
        let mut knots: Vec<[f32; 2]> = self.0.iter().map(|[x, y]| [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]).collect();
        knots.sort_by(|a, b| a[0].total_cmp(&b[0]));
        knots.dedup_by(|later, earlier| (later[0] - earlier[0]).abs() < 1e-4);
        if knots.first().is_none_or(|k| k[0] > 1e-4) {
            knots.insert(0, [0.0, 0.0]);
        }
        if knots.last().is_none_or(|k| k[0] < 1.0 - 1e-4) {
            knots.push([1.0, 1.0]);
        }
        knots
    }

    pub fn at(&self, x: f32) -> f32 {
        Self::through(&self.knots(), x)
    }

    fn through(knots: &[[f32; 2]], x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let k = knots.windows(2).position(|w| x <= w[1][0]).unwrap_or(knots.len() - 2);
        let width = |i: usize| (knots[i + 1][0] - knots[i][0]).max(1e-6);
        let secant = |i: usize| (knots[i + 1][1] - knots[i][1]) / width(i);
        let tangent = |i: usize| {
            if i == 0 {
                return secant(0);
            }
            if i == knots.len() - 1 {
                return secant(i - 1);
            }
            let (a, b) = (secant(i - 1), secant(i));
            if a * b <= 0.0 {
                return 0.0;
            }
            let (before, after) = (width(i - 1), width(i));
            let (wa, wb) = (2.0 * after + before, after + 2.0 * before);
            (wa + wb) / (wa / a + wb / b)
        };
        let h = width(k);
        let t = (x - knots[k][0]) / h;
        let (t2, t3) = (t * t, t * t * t);
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * knots[k][1] + (t3 - 2.0 * t2 + t) * h * tangent(k) + (-2.0 * t3 + 3.0 * t2) * knots[k + 1][1] + (t3 - t2) * h * tangent(k + 1);
        y.clamp(0.0, 1.0)
    }

    /// The curve read at `steps` evenly spaced inputs from 0 to 1.
    fn table(&self, steps: usize) -> Vec<f32> {
        let knots = self.knots();
        (0..steps).map(|i| Self::through(&knots, i as f32 / (steps - 1) as f32)).collect()
    }
}

/// The curves of a grade: `master` on all three channels, then each channel's own.
#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Curves {
    pub master: Curve,
    pub red: Curve,
    pub green: Curve,
    pub blue: Curve,
}

impl Curves {
    pub fn is_straight(&self) -> bool {
        [&self.master, &self.red, &self.green, &self.blue].iter().all(|c| c.is_straight())
    }
}

/// The wheels and curves of a clip's grade, after its look-up table.
#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Tone {
    pub wheels: Wheels,
    pub curves: Curves,
}

impl Tone {
    pub fn is_neutral(&self) -> bool {
        self.wheels.is_neutral() && self.curves.is_straight()
    }

    /// One 33-point table doing what `base` mixed in at `strength` (none: nothing) and
    /// then this tone do, for the compositor to apply as one.
    pub fn baked(&self, base: Option<&Lut>, strength: f32) -> Lut {
        const STEPS: usize = 1024;
        let master = self.curves.master.table(STEPS);
        let channels = [&self.curves.red, &self.curves.green, &self.curves.blue].map(|c| {
            let own = c.table(STEPS);
            master.iter().map(|m| read(&own, *m)).collect::<Vec<f32>>()
        });
        fn read(table: &[f32], x: f32) -> f32 {
            let at = x.clamp(0.0, 1.0) * (table.len() - 1) as f32;
            let i = (at as usize).min(table.len() - 2);
            table[i] + (table[i + 1] - table[i]) * (at - i as f32)
        }
        let size = 33;
        let rgb = (0..size * size * size)
            .map(|i| {
                let c = [i % size, i / size % size, i / (size * size)].map(|v| v as f32 / (size - 1) as f32);
                let c = base.map_or(c, |lut| {
                    let looked = lut.sample(c);
                    std::array::from_fn(|k| c[k] + (looked[k] - c[k]) * strength)
                });
                let c = self.wheels.apply(c);
                std::array::from_fn(|k| read(&channels[k], c[k]))
            })
            .collect();
        Lut { size, rgb }
    }
}

/// Which colours a node changes: those near `hue` (from 0 to 1, red at 0; a
/// `hue_width` of a half or more takes every hue) whose saturation and luma fall in
/// their ranges, fading out over `soft`.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Qualifier {
    pub hue: f32,
    pub hue_width: f32,
    pub saturation: [f32; 2],
    pub luma: [f32; 2],
    pub soft: f32,
}

impl Default for Qualifier {
    fn default() -> Self {
        Self { hue: 0.0, hue_width: 0.5, saturation: [0.0, 1.0], luma: [0.0, 1.0], soft: 0.05 }
    }
}

impl Qualifier {
    /// How much of `c` it takes, as the shader works it out.
    pub fn amount(&self, c: [f32; 3]) -> f32 {
        let smooth = |lo: f32, hi: f32, x: f32| {
            let t = ((x - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let (most, least) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        let spread = most - least;
        let hue = if spread < 1e-5 {
            0.0
        } else if most == c[0] {
            ((c[1] - c[2]) / spread / 6.0).rem_euclid(1.0)
        } else if most == c[1] {
            (2.0 + (c[2] - c[0]) / spread) / 6.0
        } else {
            (4.0 + (c[0] - c[1]) / spread) / 6.0
        };
        let saturation = if most > 1e-5 { spread / most } else { 0.0 };
        let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let soft = self.soft.max(1e-3);
        let off = ((hue - self.hue + 0.5).rem_euclid(1.0) - 0.5).abs();
        let by_hue = if self.hue_width >= 0.5 { 1.0 } else { 1.0 - smooth(self.hue_width, self.hue_width + soft, off) };
        let within = |range: [f32; 2], x: f32| smooth(range[0] - soft, range[0], x) * (1.0 - smooth(range[1], range[1] + soft, x));
        by_hue * within(self.saturation, saturation) * within(self.luma, luma)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum WindowShape {
    #[default]
    Circle,
    Rectangle,
}

/// Where on the picture a node changes it: a circle or a rectangle centred at `x`,
/// `y`, `width` and `height` across from its middle, all as parts of the picture,
/// turned by `rotation` degrees, its edge fading over `soft` of it; with `invert`,
/// everything outside it instead.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Window {
    pub shape: WindowShape,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub rotation: f32,
    pub soft: f32,
    pub invert: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self { shape: WindowShape::Circle, x: 0.5, y: 0.5, width: 0.25, height: 0.4, rotation: 0.0, soft: 0.3, invert: false }
    }
}

/// A correction after a clip's own grade: its wheels and curves, where its qualifier
/// and its window let it. A `parallel` node works on what the node before it was
/// given, and the two are averaged, as Resolve's parallel nodes are.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Node {
    pub tone: Tone,
    pub qualifier: Option<Qualifier>,
    pub window: Option<Window>,
    pub parallel: bool,
    pub enabled: bool,
    /// Where tracking found the window going: at each of these seconds of the source,
    /// how far across and down it moved, as parts of the picture.
    pub tracked: Vec<[f32; 3]>,
}

impl Default for Node {
    fn default() -> Self {
        Self { tone: Tone::default(), qualifier: None, window: None, parallel: false, enabled: true, tracked: Vec::new() }
    }
}

impl Node {
    /// The window at `source` seconds of the clip's source, moved as tracking found.
    pub fn window_at(&self, source: f32) -> Option<Window> {
        let mut window = self.window?;
        let after = self.tracked.iter().position(|p| p[0] > source);
        let [dx, dy] = match after {
            _ if self.tracked.is_empty() => [0.0, 0.0],
            Some(0) => [self.tracked[0][1], self.tracked[0][2]],
            None => self.tracked.last().map_or([0.0, 0.0], |p| [p[1], p[2]]),
            Some(i) => {
                let (a, b) = (self.tracked[i - 1], self.tracked[i]);
                let t = ((source - a[0]) / (b[0] - a[0]).max(1e-6)).clamp(0.0, 1.0);
                [a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
            }
        };
        window.x += dx;
        window.y += dy;
        Some(window)
    }
}

/// How a clip's file holds its colour: as it shows (Rec.709), in a camera's log
/// encoding and gamut, or as HDR. Anything but Rec.709 is turned into Rec.709 before
/// the grade, with highlights rolled off rather than clipped.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum SourceColour {
    #[default]
    Rec709,
    SLog3,
    VLog,
    LogC3,
    Pq,
    Hlg,
}

impl SourceColour {
    pub const ALL: [SourceColour; 6] = [SourceColour::Rec709, SourceColour::SLog3, SourceColour::VLog, SourceColour::LogC3, SourceColour::Pq, SourceColour::Hlg];

    pub fn name(self) -> &'static str {
        match self {
            SourceColour::Rec709 => "Rec.709, as it is",
            SourceColour::SLog3 => "Sony S-Log3 / S-Gamut3.Cine",
            SourceColour::VLog => "Panasonic V-Log / V-Gamut",
            SourceColour::LogC3 => "ARRI LogC3 / Wide Gamut 3",
            SourceColour::Pq => "HDR PQ (Rec.2100)",
            SourceColour::Hlg => "HDR HLG (Rec.2100)",
        }
    }

    /// Scene light, 1 for diffuse white, from the file's code values.
    fn linear(self, v: f32) -> f32 {
        match self {
            SourceColour::Rec709 => v,
            SourceColour::SLog3 => {
                let code = v * 1023.0;
                if code >= 171.210_3 { 10f32.powf((code - 420.0) / 261.5) * 0.19 - 0.01 } else { (code - 95.0) * 0.011_25 / (171.210_3 - 95.0) }
            }
            SourceColour::VLog => {
                if v < 0.181 { (v - 0.125) / 5.6 } else { 10f32.powf((v - 0.598_206) / 0.241_514) - 0.008_73 }
            }
            SourceColour::LogC3 => {
                if v > 5.367_655 * 0.010_591 + 0.092_809 { (10f32.powf((v - 0.385_537) / 0.247_19) - 0.052_272) / 5.555_556 } else { (v - 0.092_809) / 5.367_655 }
            }
            SourceColour::Pq => {
                let (m1, m2, c1, c2, c3) = (0.159_301_76, 78.843_75, 0.835_937_5, 18.851_563, 18.6875);
                let p = v.max(0.0).powf(1.0 / m2);
                let nits = ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1) * 10_000.0;
                nits / 203.0
            }
            SourceColour::Hlg => {
                let (a, b, c) = (0.178_832_77, 0.284_668_92, 0.559_910_7);
                let scene = if v <= 0.5 { v * v / 3.0 } else { (((v - c) / a).exp() + b) / 12.0 };
                1000.0 * scene.max(0.0).powf(1.2) / 203.0
            }
        }
    }

    fn to_rec709(self) -> [[f32; 3]; 3] {
        match self {
            SourceColour::Rec709 => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            SourceColour::SLog3 => [[1.626_947_4, -0.540_138_5, -0.086_808_87], [-0.178_515_53, 1.417_940_9, -0.239_425_4], [-0.044_436_115, -0.195_919_97, 1.240_356_1]],
            SourceColour::VLog => [[1.806_576, -0.695_697, -0.110_879], [-0.170_090, 1.305_955, -0.135_865], [-0.025_206, -0.154_468, 1.179_674]],
            SourceColour::LogC3 => [[1.617_523, -0.537_287, -0.080_237], [-0.070_573, 1.334_613, -0.264_04], [-0.021_102, -0.226_954, 1.248_056]],
            SourceColour::Pq | SourceColour::Hlg => [[1.660_491, -0.587_641, -0.072_85], [-0.124_550, 1.132_9, -0.008_349], [-0.018_151, -0.100_579, 1.118_73]],
        }
    }

    /// The Rec.709 colour the file's `c` shows as.
    pub fn to_display(self, c: [f32; 3]) -> [f32; 3] {
        self.displayed(c, true)
    }

    /// `to_display` for an HDR picture: light past white kept above 1 instead of
    /// rolled off below it.
    pub fn to_open_display(self, c: [f32; 3]) -> [f32; 3] {
        self.displayed(c, false)
    }

    fn displayed(self, c: [f32; 3], roll_off: bool) -> [f32; 3] {
        if self == SourceColour::Rec709 {
            return c;
        }
        let light = c.map(|v| self.linear(v));
        let m = self.to_rec709();
        let shoulder = |x: f32| {
            const KNEE: f32 = 0.6;
            if x <= KNEE || !roll_off { x.max(0.0) } else { KNEE + (1.0 - KNEE) * (1.0 - (-(x - KNEE) / (1.0 - KNEE)).exp()) }
        };
        std::array::from_fn(|i| shoulder(m[i][0] * light[0] + m[i][1] * light[1] + m[i][2] * light[2]).powf(1.0 / 2.4))
    }

    /// The table that does `to_display`, 65 points a side.
    pub fn table(self) -> Lut {
        self.table_of(true)
    }

    /// The table that does `to_open_display`, 65 points a side.
    pub fn open_table(self) -> Lut {
        self.table_of(false)
    }

    fn table_of(self, roll_off: bool) -> Lut {
        let size = 65;
        let rgb = (0..size * size * size).map(|i| self.displayed([i % size, i / size % size, i / (size * size)].map(|v| v as f32 / (size - 1) as f32), roll_off)).collect();
        Lut { size, rgb }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum KeyKind {
    #[default]
    Chroma,
    Luma,
}

/// What a layer leaves out so the layers under it show: for `Chroma`, colours within
/// `tolerance` of `colour` (in Rec.709 chroma), with what is left of that colour
/// spilled onto the rest taken back by `spill`; for `Luma`, what is darker than
/// `tolerance` (or lighter, with `invert`). The edge fades over `soft`.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Keyer {
    pub kind: KeyKind,
    pub colour: [f32; 3],
    pub tolerance: f32,
    pub soft: f32,
    pub spill: f32,
    pub invert: bool,
}

impl Default for Keyer {
    fn default() -> Self {
        Self { kind: KeyKind::Chroma, colour: [0.1, 0.75, 0.2], tolerance: 0.12, soft: 0.08, spill: 0.6, invert: false }
    }
}

fn chroma(c: [f32; 3]) -> [f32; 2] {
    let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    [(c[2] - luma) / 1.8556, (c[0] - luma) / 1.5748]
}

impl Keyer {
    /// How much of `c` stays, from 0 (keyed out) to 1, as the shader works it out.
    pub fn matte(&self, c: [f32; 3]) -> f32 {
        let smooth = |lo: f32, hi: f32, x: f32| {
            let t = ((x - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        match self.kind {
            KeyKind::Chroma => {
                let (a, b) = (chroma(c), chroma(self.colour));
                smooth(self.tolerance, self.tolerance + self.soft.max(1e-3), ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt())
            }
            KeyKind::Luma => {
                let kept = smooth(self.tolerance - self.soft.max(1e-3), self.tolerance, 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]);
                if self.invert { 1.0 - kept } else { kept }
            }
        }
    }

    /// The key colour's chroma, for the shader.
    pub fn chroma(&self) -> [f32; 2] {
        chroma(self.colour)
    }
}

/// Smooths `current` toward `previous`, the frame before it as already smoothed,
/// channel by channel, where the two differ by little: the less they differ and the
/// higher `strength` (0 to 1), the more of the previous frame is kept, so still parts
/// settle and moving ones are left alone.
pub fn steady(previous: &[u8], current: &mut [u8], strength: f32) {
    let reach = 6.0 + 30.0 * strength.clamp(0.0, 1.0);
    let most = 0.75 * strength.clamp(0.0, 1.0);
    for (now, before) in current.iter_mut().zip(previous) {
        let gap = (f32::from(*before) - f32::from(*now)).abs();
        if gap < reach {
            let keep = most * (1.0 - gap / reach);
            *now = (f32::from(*now) + (f32::from(*before) - f32::from(*now)) * keep).round() as u8;
        }
    }
}

const REC709_TO_AP1: [[f32; 3]; 3] = [[0.613_097, 0.339_523, 0.047_379], [0.070_194, 0.916_354, 0.013_452], [0.020_616, 0.109_570, 0.869_815]];
const AP1_TO_REC709: [[f32; 3]; 3] = [[1.704_859, -0.621_715, -0.083_299], [-0.130_078, 1.140_734, -0.010_560], [-0.023_964, -0.128_975, 1.153_013]];

fn times(m: [[f32; 3]; 3], c: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2])
}

/// ACEScct's code value for scene light `light`.
pub fn acescct_encode(light: f32) -> f32 {
    if light <= 0.007_812_5 { 10.540_238 * light + 0.072_905_53 } else { (light.log2() + 9.72) / 17.52 }
}

/// The scene light ACEScct's code value `code` stands for.
pub fn acescct_decode(code: f32) -> f32 {
    if code <= 0.155_251_14 { (code - 0.072_905_53) / 10.540_238 } else { 2f32.powf(code * 17.52 - 9.72) }
}

impl SourceColour {
    /// Scene light in Rec.709 primaries from the file's code values: a log or HDR
    /// file's decoded as it was shot, a Rec.709 file's taken from its display gamma.
    pub fn scene_linear(self, c: [f32; 3]) -> [f32; 3] {
        if self == SourceColour::Rec709 {
            return c.map(|v| v.max(0.0).powf(2.4));
        }
        times(self.to_rec709(), c.map(|v| self.linear(v)))
    }

    /// The table that brings this source into ACEScct (AP1 primaries), the space an
    /// ACES project grades in.
    pub fn aces_table(self) -> Lut {
        let size = 65;
        let rgb = (0..size * size * size)
            .map(|i| {
                let c = [i % size, i / size % size, i / (size * size)].map(|v| v as f32 / (size - 1) as f32);
                times(REC709_TO_AP1, self.scene_linear(c)).map(acescct_encode)
            })
            .collect();
        Lut { size, rgb }
    }
}

/// The ACES output transform for a Rec.709 display, as the widely used fit of the
/// RRT and ODT (Stephen Hill's, from his BakingLab, MIT licence) does it: from
/// ACEScct to display code values.
pub fn aces_view(code: [f32; 3]) -> [f32; 3] {
    const INPUT: [[f32; 3]; 3] = [[0.597_19, 0.354_58, 0.048_23], [0.076_00, 0.908_34, 0.015_66], [0.028_40, 0.133_83, 0.837_77]];
    const OUTPUT: [[f32; 3]; 3] = [[1.604_75, -0.531_08, -0.073_67], [-0.102_08, 1.108_13, -0.006_05], [-0.003_27, -0.072_76, 1.076_02]];
    let fit = |v: f32| (v * (v + 0.024_578_6) - 0.000_090_537) / (v * (0.983_729 * v + 0.432_951) + 0.238_081);
    let rec709 = times(AP1_TO_REC709, code.map(acescct_decode)).map(|v| v.max(0.0));
    times(OUTPUT, times(INPUT, rec709).map(fit)).map(|v| v.clamp(0.0, 1.0).powf(1.0 / 2.4))
}

/// `aces_view` as a table, 33 points a side.
pub fn aces_view_table() -> Lut {
    let size = 33;
    let rgb = (0..size * size * size).map(|i| aces_view([i % size, i / size % size, i / (size * size)].map(|v| v as f32 / (size - 1) as f32))).collect();
    Lut { size, rgb }
}

/// How many nodes a clip can have after its own grade.
pub const MAX_NODES: usize = 3;

/// A 3D colour look-up table: `size`³ colours, red changing fastest, then green, then
/// blue, each from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut {
    pub size: usize,
    pub rgb: Vec<[f32; 3]>,
}

impl Lut {
    /// The table that changes nothing.
    pub fn identity() -> Lut {
        Lut { size: 2, rgb: (0..8).map(|i| [(i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2 & 1) as f32]).collect() }
    }

    /// The colour the table gives `c`, between its points as the GPU reads it.
    pub fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let n = self.size;
        let at = c.map(|v| v.clamp(0.0, 1.0) * (n - 1) as f32);
        let low = at.map(|v| (v as usize).min(n - 2));
        let part: [f32; 3] = std::array::from_fn(|k| at[k] - low[k] as f32);
        let mut out = [0.0; 3];
        for corner in 0..8 {
            let pick = |k: usize| corner >> k & 1;
            let weight: f32 = (0..3).map(|k| if pick(k) == 1 { part[k] } else { 1.0 - part[k] }).product();
            let point = self.rgb[(low[0] + pick(0)) + (low[1] + pick(1)) * n + (low[2] + pick(2)) * n * n];
            (0..3).for_each(|k| out[k] += point[k] * weight);
        }
        out
    }

    /// The file extensions `read` understands.
    pub const EXTENSIONS: [&'static str; 5] = ["cube", "3dl", "csp", "spi3d", "spi1d"];

    /// Reads a look-up table file of any kind `EXTENSIONS` lists, by its extension.
    pub fn read(file: &Path) -> std::result::Result<Lut, String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("Could not read {}: {e}", file.display()))?;
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "3dl" => Self::parse_3dl(&text),
            "csp" => Self::parse_csp(&text),
            "spi3d" => Self::parse_spi3d(&text),
            "spi1d" => Self::parse_spi1d(&text),
            _ => Self::parse_cube(&text),
        }
    }

    /// A 3D table that applies one curve to each channel, each sampled evenly over 0
    /// to 1.
    pub fn from_curves(curves: [&[f32]; 3]) -> Lut {
        let read = |table: &[f32], x: f32| match table.len() {
            0 => x,
            1 => table[0],
            n => {
                let at = x.clamp(0.0, 1.0) * (n - 1) as f32;
                let i = (at as usize).min(n - 2);
                table[i] + (table[i + 1] - table[i]) * (at - i as f32)
            }
        };
        let size = 33;
        let rgb = (0..size * size * size).map(|i| {
            let c = [i % size, i / size % size, i / (size * size)].map(|v| v as f32 / (size - 1) as f32);
            std::array::from_fn(|k| read(curves[k], c[k]))
        });
        Lut { size, rgb: rgb.collect() }
    }

    fn numbers(line: &str) -> Option<Vec<f32>> {
        line.split_whitespace().map(|v| v.parse().ok()).collect()
    }

    /// Reads the text of a `.cube` file, the kind Resolve and most colour tools write:
    /// a 3D table, or a 1D one per channel. Its domain is taken as 0 to 1.
    pub fn parse_cube(text: &str) -> std::result::Result<Lut, String> {
        let (mut size, mut size_1d) = (0, 0);
        let mut rgb = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(n) = line.strip_prefix("LUT_3D_SIZE") {
                size = n.trim().parse().map_err(|_| format!("{line} is not a table size"))?;
            } else if let Some(n) = line.strip_prefix("LUT_1D_SIZE") {
                size_1d = n.trim().parse().map_err(|_| format!("{line} is not a table size"))?;
            } else if !line.starts_with(|c: char| c.is_ascii_alphabetic()) {
                let values = Self::numbers(line).ok_or_else(|| format!("{line} is not a colour"))?;
                if let [r, g, b] = values[..] {
                    rgb.push([r, g, b]);
                }
            }
        }
        if size == 0 && size_1d >= 2 && rgb.len() == size_1d {
            let channel = |k: usize| rgb.iter().map(|c| c[k]).collect::<Vec<f32>>();
            let (r, g, b) = (channel(0), channel(1), channel(2));
            return Ok(Self::from_curves([&r, &g, &b]));
        }
        if !(2..=256).contains(&size) || rgb.len() != size * size * size {
            return Err("This is not a .cube table".to_owned());
        }
        Ok(Lut { size, rgb })
    }

    /// Reads a `.3dl` table (Autodesk, Lustre, Nuke): a line of input steps that gives
    /// its size, then integer colours with blue changing fastest, scaled by the largest
    /// value's bit depth.
    pub fn parse_3dl(text: &str) -> std::result::Result<Lut, String> {
        let rows: Vec<Vec<f32>> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(|c: char| c.is_ascii_alphabetic())).filter_map(Self::numbers).collect();
        let steps = rows.iter().find(|r| r.len() > 3).map_or(0, Vec::len);
        let colours: Vec<[f32; 3]> = rows.iter().filter(|r| r.len() == 3).map(|r| [r[0], r[1], r[2]]).collect();
        let size = if steps > 0 { steps } else { (colours.len() as f64).cbrt().round() as usize };
        if !(2..=256).contains(&size) || colours.len() != size * size * size {
            return Err("This is not a 3D .3dl table".to_owned());
        }
        let most = colours.iter().flatten().fold(0f32, |a, b| a.max(*b));
        let depth = [1.0, 1023.0, 4095.0, 65535.0].into_iter().find(|d| most <= *d).unwrap_or(most);
        let rgb = (0..size * size * size)
            .map(|i| {
                let (r, g, b) = (i % size, i / size % size, i / (size * size));
                colours[(r * size + g) * size + b].map(|v| v / depth)
            })
            .collect();
        Ok(Lut { size, rgb })
    }

    /// Reads a Cinespace `.csp` table: a shaper curve for each channel, then a 3D table
    /// with red changing fastest, made into one table.
    pub fn parse_csp(text: &str) -> std::result::Result<Lut, String> {
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.first().is_none_or(|l| !l.starts_with("CSPLUTV100")) || lines.get(1) != Some(&"3D") {
            return Err("This is not a 3D .csp table".to_owned());
        }
        let mut at = 2;
        if lines.get(at) == Some(&"BEGIN METADATA") {
            at = lines.iter().position(|l| *l == "END METADATA").ok_or("The table's metadata never ends")? + 1;
        }
        let mut shapers: Vec<(Vec<f32>, Vec<f32>)> = Vec::new();
        for _ in 0..3 {
            let input = lines.get(at + 1).and_then(|l| Self::numbers(l)).ok_or("A shaper is cut short")?;
            let output = lines.get(at + 2).and_then(|l| Self::numbers(l)).ok_or("A shaper is cut short")?;
            shapers.push((input, output));
            at += 3;
        }
        let size = lines.get(at).and_then(|l| Self::numbers(l)).and_then(|n| n.first().copied()).ok_or("The table has no size")? as usize;
        let colours: Vec<[f32; 3]> = lines[at + 1..].iter().filter_map(|l| Self::numbers(l)).filter(|n| n.len() == 3).map(|n| [n[0], n[1], n[2]]).collect();
        if !(2..=256).contains(&size) || colours.len() != size * size * size {
            return Err("This is not a 3D .csp table".to_owned());
        }
        let cube = Lut { size, rgb: colours };
        let shape = |(input, output): &(Vec<f32>, Vec<f32>), x: f32| {
            let n = input.len().min(output.len());
            if n < 2 {
                return x;
            }
            let i = input[..n].windows(2).position(|w| x <= w[1]).unwrap_or(n - 2);
            let t = ((x - input[i]) / (input[i + 1] - input[i]).max(1e-9)).clamp(0.0, 1.0);
            output[i] + (output[i + 1] - output[i]) * t
        };
        let out = 33;
        let rgb = (0..out * out * out)
            .map(|i| {
                let c = [i % out, i / out % out, i / (out * out)].map(|v| v as f32 / (out - 1) as f32);
                cube.sample(std::array::from_fn(|k| shape(&shapers[k], c[k])))
            })
            .collect();
        Ok(Lut { size: out, rgb })
    }

    /// Reads a Sony Imageworks `.spi3d` table: its size, then each point's place and
    /// colour.
    pub fn parse_spi3d(text: &str) -> std::result::Result<Lut, String> {
        let rows: Vec<Vec<f32>> = text.lines().skip(2).filter_map(|l| Self::numbers(l.trim())).filter(|r| !r.is_empty()).collect();
        let size = rows.first().filter(|r| r.len() == 3).map_or(0, |r| r[0] as usize);
        if !(2..=256).contains(&size) {
            return Err("This is not a .spi3d table".to_owned());
        }
        let mut rgb = vec![[0.0; 3]; size * size * size];
        let mut filled = 0;
        for row in rows[1..].iter().filter(|r| r.len() == 6) {
            let [r, g, b] = [row[0], row[1], row[2]].map(|v| v as usize);
            if r < size && g < size && b < size {
                rgb[r + g * size + b * size * size] = [row[3], row[4], row[5]];
                filled += 1;
            }
        }
        if filled != rgb.len() {
            return Err("The .spi3d table is missing points".to_owned());
        }
        Ok(Lut { size, rgb })
    }

    /// Reads a Sony Imageworks `.spi1d` table: one curve for all channels or one each,
    /// over the range its `From` line gives.
    pub fn parse_spi1d(text: &str) -> std::result::Result<Lut, String> {
        let mut from = (0.0f32, 1.0f32);
        let mut values: Vec<Vec<f32>> = Vec::new();
        let mut inside = false;
        for line in text.lines().map(str::trim) {
            if let Some(range) = line.strip_prefix("From") {
                if let Some([a, b]) = Self::numbers(range).as_deref().and_then(|n| <[f32; 2]>::try_from(n).ok()).map(|v| [v[0], v[1]]) {
                    from = (a, b);
                }
            } else if line == "{" {
                inside = true;
            } else if line == "}" {
                inside = false;
            } else if inside && let Some(n) = Self::numbers(line).filter(|n| !n.is_empty()) {
                values.push(n);
            }
        }
        if values.len() < 2 || from.1 <= from.0 {
            return Err("This is not a .spi1d table".to_owned());
        }
        let channel = |k: usize| -> Vec<f32> {
            let span = from.1 - from.0;
            let n = 65;
            (0..n)
                .map(|i| {
                    let x = (i as f32 / (n - 1) as f32 - from.0) / span * (values.len() - 1) as f32;
                    let j = (x.max(0.0) as usize).min(values.len() - 2);
                    let t = (x - j as f32).clamp(0.0, 1.0);
                    let pick = |row: &Vec<f32>| row.get(k).or(row.first()).copied().unwrap_or(0.0);
                    pick(&values[j]) + (pick(&values[j + 1]) - pick(&values[j])) * t
                })
                .collect()
        };
        let (r, g, b) = (channel(0), channel(1), channel(2));
        Ok(Self::from_curves([&r, &g, &b]))
    }
}

/// Ready-made looks: a name, a grade, and whether the picture goes grey or sepia with a
/// vignette of some strength.
pub const FILTERS: [(&str, ColorGrade, bool, bool, f32); 8] = [
    ("None", ColorGrade { brightness: 0.0, contrast: 0.0, saturation: 0.0, temperature: 0.0, exposure: 0.0 }, false, false, 0.0),
    ("Vivid", ColorGrade { brightness: 0.0, contrast: 0.18, saturation: 0.35, temperature: 0.0, exposure: 0.05 }, false, false, 0.0),
    ("Warm", ColorGrade { brightness: 0.02, contrast: 0.05, saturation: 0.1, temperature: 0.45, exposure: 0.0 }, false, false, 0.0),
    ("Cool", ColorGrade { brightness: 0.0, contrast: 0.08, saturation: -0.05, temperature: -0.45, exposure: 0.0 }, false, false, 0.0),
    ("Faded", ColorGrade { brightness: 0.12, contrast: -0.3, saturation: -0.3, temperature: 0.1, exposure: 0.0 }, false, false, 0.15),
    ("Mono", ColorGrade { brightness: 0.0, contrast: 0.1, saturation: 0.0, temperature: 0.0, exposure: 0.0 }, true, false, 0.0),
    ("Noir", ColorGrade { brightness: -0.05, contrast: 0.45, saturation: 0.0, temperature: 0.0, exposure: -0.1 }, true, false, 0.55),
    ("Vintage", ColorGrade { brightness: 0.05, contrast: -0.1, saturation: -0.2, temperature: 0.2, exposure: 0.0 }, false, true, 0.35),
];

/// Non-destructive per-clip visual effects.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Effects {
    pub grayscale: bool,
    pub sepia: bool,
    /// 0.0 to 1.0.
    pub vignette: f32,
    /// 0.0 to 10.0 px box-blur radius.
    pub blur: f32,
    /// 0.0 to 1.0 unsharp mask strength.
    pub sharpen: f32,
    /// Fade-in duration in seconds, from nothing to the whole picture.
    pub fade_in: f32,
    /// Fade-out duration in seconds, from the whole picture to nothing.
    pub fade_out: f32,
    /// 0.0 to 1.0: noise smoothed within a frame, edges kept.
    pub denoise: f32,
    /// 0.0 to 1.0: noise smoothed from frame to frame where the picture holds still.
    pub denoise_time: f32,
    /// The colour the clip's end goes to, and over how long.
    pub dip: Option<Dip>,
}

/// The colour a clip's end dips to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum DipColour {
    Black,
    White,
}

impl DipColour {
    /// The colour as Rec.709 RGB, white at diffuse white.
    pub fn rgb(self) -> [f32; 3] {
        match self {
            DipColour::Black => [0.0; 3],
            DipColour::White => [1.0; 3],
        }
    }
}

/// A clip's end going to a colour over its last `secs` seconds.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Dip {
    /// The colour the end goes to.
    pub colour: DipColour,
    /// Seconds from where the dip begins to the clip's end.
    pub secs: f32,
}

impl Effects {
    pub fn is_neutral(&self) -> bool {
        !self.changes_pixels() && self.fade_in < 1e-4 && self.fade_out < 1e-4 && self.dip.is_none()
    }

    /// The colour the clip dips to `clip_time` seconds into its `clip_len`, and how
    /// far, from 0 where its last `secs` begin to 1 at its end; none before that.
    pub fn dip_at(&self, clip_time: f32, clip_len: f32) -> Option<([f32; 3], f32)> {
        let dip = self.dip.filter(|d| d.secs > 1e-3)?;
        let amount = ((clip_time - (clip_len - dip.secs)) / dip.secs).clamp(0.0, 1.0);
        (amount > 0.0).then(|| (dip.colour.rgb(), amount))
    }

    fn changes_pixels(&self) -> bool {
        self.grayscale || self.sepia || self.vignette >= 1e-4 || self.blur >= 0.25 || self.sharpen >= 1e-4 || self.denoise >= 1e-4
    }

    /// How much of the clip shows `clip_time` seconds into its `clip_len`: less during
    /// its fades in and out.
    pub fn fade_at(&self, clip_time: f32, clip_len: f32) -> f32 {
        let mut fade = 1.0f32;
        if self.fade_in > 1e-3 && clip_time < self.fade_in {
            fade = fade.min((clip_time / self.fade_in).clamp(0.0, 1.0));
        }
        if self.fade_out > 1e-3 && clip_len > 0.0 && clip_time > clip_len - self.fade_out {
            fade = fade.min(((clip_len - clip_time) / self.fade_out).clamp(0.0, 1.0));
        }
        fade
    }
}

/// How a layer mixes with what is under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Screen,
    Multiply,
}

impl Blend {
    pub const ALL: [Blend; 4] = [Blend::Normal, Blend::Add, Blend::Screen, Blend::Multiply];

    pub fn name(self) -> &'static str {
        match self {
            Blend::Normal => "Normal",
            Blend::Add => "Add",
            Blend::Screen => "Screen",
            Blend::Multiply => "Multiply",
        }
    }
}

/// Where a video or photo layer sits on the canvas: its middle at `x`, `y` (0 to 1
/// across and down), `scale` times the size that fits the canvas, turned `rotation`
/// degrees clockwise, showing `opacity` of itself, mixed by `blend`.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Transform {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub rotation: f32,
    pub opacity: f32,
    pub blend: Blend,
}

impl Default for Transform {
    fn default() -> Self {
        Self { x: 0.5, y: 0.5, scale: 1.0, rotation: 0.0, opacity: 1.0, blend: Blend::Normal }
    }
}

/// What shows where no layer covers the canvas.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Background {
    #[default]
    Black,
    White,
    /// The bottom picture, stretched to cover the canvas and blurred.
    Blur,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// A text overlay positioned in normalized canvas coordinates (0..1).
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextOverlay {
    pub text: String,
    /// Font size in pixels at 1080p height (scaled proportionally for other resolutions).
    pub font_size: f32,
    pub bold: bool,
    pub color: [u8; 4],
    pub bg_color: Option<[u8; 4]>,
    /// Center X in 0.0..=1.0 of frame width.
    pub x: f32,
    /// Center Y in 0.0..=1.0 of frame height.
    pub y: f32,
    pub align: TextAlign,
    pub opacity: f32,
    /// The font's family name, as Windows knows it.
    pub font: String,
    /// A line around each letter, in this colour.
    pub outline: Option<[u8; 4]>,
    /// The outline's width in pixels at 1080p.
    pub outline_width: f32,
    /// A soft dark copy of the text behind it, down and to the right.
    pub shadow: bool,
    pub motion_in: TextMotion,
    pub motion_out: TextMotion,
    /// How long each of the two motions takes, in seconds.
    pub motion_secs: f32,
}

/// How text comes on or goes off.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum TextMotion {
    #[default]
    None,
    Fade,
    /// Fades in while rising into place.
    Rise,
    /// Fades in while growing into place.
    Pop,
    /// Letters appear one after another.
    Typewriter,
}

impl TextMotion {
    pub const ALL: [TextMotion; 5] = [TextMotion::None, TextMotion::Fade, TextMotion::Rise, TextMotion::Pop, TextMotion::Typewriter];

    pub fn name(self) -> &'static str {
        match self {
            TextMotion::None => "None",
            TextMotion::Fade => "Fade",
            TextMotion::Rise => "Rise",
            TextMotion::Pop => "Pop",
            TextMotion::Typewriter => "Typewriter",
        }
    }
}

pub const FONTS: [&str; 8] = ["Segoe UI", "Arial", "Bahnschrift", "Georgia", "Impact", "Consolas", "Comic Sans MS", "Times New Roman"];

impl TextOverlay {
    /// The text as it shows `t` seconds into a clip `len` seconds long, part way through
    /// its motion in or out.
    pub fn at(&self, t: f32, len: f32) -> TextOverlay {
        let mut shown = self.clone();
        let secs = self.motion_secs.max(0.05);
        for (motion, left) in [(self.motion_in, t), (self.motion_out, len - t)] {
            let raw = (left / secs).clamp(0.0, 1.0);
            let q = raw * raw * (3.0 - 2.0 * raw);
            match motion {
                TextMotion::None => {}
                TextMotion::Fade => shown.opacity *= q,
                TextMotion::Rise => {
                    shown.opacity *= q;
                    shown.y += (1.0 - q) * 0.06;
                }
                TextMotion::Pop => {
                    shown.opacity *= q;
                    shown.font_size *= 0.6 + 0.4 * q;
                }
                TextMotion::Typewriter => {
                    let count = shown.text.chars().count();
                    shown.text = shown.text.chars().take((raw * count as f32).ceil() as usize).collect();
                }
            }
        }
        shown
    }
}

impl Default for TextOverlay {
    fn default() -> Self {
        Self {
            text: "Your text here".to_owned(),
            font_size: 56.0,
            bold: true,
            color: [255, 255, 255, 255],
            bg_color: Some([0, 0, 0, 150]),
            x: 0.5,
            y: 0.82,
            align: TextAlign::Center,
            opacity: 1.0,
            font: FONTS[0].to_owned(),
            outline: None,
            outline_width: 3.0,
            shadow: false,
            motion_in: TextMotion::None,
            motion_out: TextMotion::None,
            motion_secs: 0.5,
        }
    }
}

/// Loads a photo (PNG, JPEG, BMP, GIF first frame) via WIC into tightly packed RGBA pixels.
/// If `max_size` is provided, scales down proportionally to fit within it.
pub fn load_photo(file: &Path, max_size: Option<(u32, u32)>) -> Result<(usize, usize, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnLoad)?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let scale = max_size.map_or(1.0, |(max_w, max_h)| (max_w as f64 / width.max(1) as f64).min(max_h as f64 / height.max(1) as f64).min(1.0));
        let source: IWICBitmapSource = if scale < 1.0 {
            let tw = ((width as f64 * scale).round() as u32).max(1);
            let th = ((height as f64 * scale).round() as u32).max(1);
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&frame, tw, th, WICBitmapInterpolationModeFant)?;
            width = tw;
            height = th;
            scaler.cast()?
        } else {
            frame.cast()?
        };
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&source, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
        Ok((width as usize, height as usize, rgba))
    }
}

/// Renders a `TextOverlay` onto an RGBA canvas through GDI, in the overlay's font.
pub fn composite_text(rgba: &mut [u8], w: usize, h: usize, overlay: &TextOverlay) {
    if overlay.text.trim().is_empty() || overlay.opacity <= 1e-3 || w == 0 || h == 0 {
        return;
    }
    let scale = (h as f32 / 1080.0).max(0.2);
    let px_height = (overlay.font_size * scale).round().clamp(10.0, 400.0) as i32;
    let box_w = ((w as f32 * 0.72) as i32).max(32);
    let box_h = ((h as f32 * 0.7) as i32).max(px_height * 2);

    let wide: Vec<u16> = overlay.text.encode_utf16().collect();
    let align = match overlay.align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
        TextAlign::Right => DT_RIGHT,
    };

    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: box_w,
                biHeight: -box_h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return;
        };
        let old_bmp = SelectObject(dc, bmp.into());
        let font = CreateFontW(
            -px_height,
            0,
            0,
            0,
            if overlay.bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            &HSTRING::from(overlay.font.as_str()),
        );
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut rect = RECT { left: 0, top: 0, right: box_w, bottom: box_h };
        let mut text_buf = wide;
        let _ = DrawTextW(dc, &mut text_buf, &mut rect, align | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX);

        let pixels = std::slice::from_raw_parts(bits as *const u8, (box_w * box_h * 4) as usize);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (box_w as usize, box_h as usize, 0usize, 0usize);
        for y in 0..box_h as usize {
            for x in 0..box_w as usize {
                let i = (y * box_w as usize + x) * 4;
                if pixels[i] | pixels[i + 1] | pixels[i + 2] != 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }

        if min_x <= max_x && min_y <= max_y {
            let tw = max_x - min_x + 1;
            let th = max_y - min_y + 1;
            let cx = (overlay.x.clamp(0.0, 1.0) * w as f32).round() as isize;
            let cy = (overlay.y.clamp(0.0, 1.0) * h as f32).round() as isize;
            let ox = cx - (tw as isize) / 2;
            let oy = cy - (th as isize) / 2;

            if let Some([br, bg, bb, ba]) = overlay.bg_color {
                let pad_x = (px_height as f32 * 0.35).round() as isize;
                let pad_y = (px_height as f32 * 0.22).round() as isize;
                let bx0 = (ox - pad_x).max(0) as usize;
                let by0 = (oy - pad_y).max(0) as usize;
                let bx1 = (ox + tw as isize + pad_x).min(w as isize).max(0) as usize;
                let by1 = (oy + th as isize + pad_y).min(h as isize).max(0) as usize;
                let alpha = (ba as f32 / 255.0) * overlay.opacity;
                let inv = 1.0 - alpha;
                for y in by0..by1 {
                    for x in bx0..bx1 {
                        let o = (y * w + x) * 4;
                        rgba[o] = (rgba[o] as f32 * inv + br as f32 * alpha) as u8;
                        rgba[o + 1] = (rgba[o + 1] as f32 * inv + bg as f32 * alpha) as u8;
                        rgba[o + 2] = (rgba[o + 2] as f32 * inv + bb as f32 * alpha) as u8;
                    }
                }
            }

            let ring = if overlay.outline.is_some() { (overlay.outline_width * scale).round().clamp(1.0, 40.0) as usize } else { 0 };
            let drop = if overlay.shadow { (px_height as f32 * 0.06).round().max(2.0) as usize } else { 0 };
            let pad = ring + drop * 2;
            let (gw, gh) = (tw + pad * 2, th + pad * 2);
            let mut glyphs = vec![0f32; gw * gh];
            for y in 0..th {
                for x in 0..tw {
                    let si = ((min_y + y) * box_w as usize + min_x + x) * 4;
                    glyphs[(y + pad) * gw + x + pad] = (pixels[si] as f32 + pixels[si + 1] as f32 + pixels[si + 2] as f32) / (3.0 * 255.0);
                }
            }
            let mut paint = |mask: &[f32], at: (isize, isize), [r, g, b, a]: [u8; 4], strength: f32| {
                let alpha = a as f32 / 255.0 * strength;
                for (my, row) in mask.chunks_exact(gw).enumerate() {
                    let dy = at.1 + my as isize;
                    if dy < 0 || dy >= h as isize {
                        continue;
                    }
                    for (mx, cover) in row.iter().enumerate() {
                        let dx = at.0 + mx as isize;
                        let a = cover * alpha;
                        if dx < 0 || dx >= w as isize || a <= 0.002 {
                            continue;
                        }
                        let o = (dy as usize * w + dx as usize) * 4;
                        let keep = 1.0 - a;
                        rgba[o] = (rgba[o] as f32 * keep + r as f32 * a) as u8;
                        rgba[o + 1] = (rgba[o + 1] as f32 * keep + g as f32 * a) as u8;
                        rgba[o + 2] = (rgba[o + 2] as f32 * keep + b as f32 * a) as u8;
                    }
                }
            };
            let at = (ox - pad as isize, oy - pad as isize);
            let outlined = if ring > 0 { spread(&glyphs, gw, gh, ring) } else { glyphs.clone() };
            if drop > 0 {
                let shadow = soften(&outlined, gw, gh, drop);
                paint(&shadow, (at.0 + drop as isize, at.1 + drop as isize), [0, 0, 0, 255], 0.6 * overlay.opacity);
            }
            if let Some(color) = overlay.outline {
                paint(&outlined, at, color, overlay.opacity);
            }
            paint(&glyphs, at, overlay.color, overlay.opacity);
        }

        SelectObject(dc, old_font);
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
    }
}

/// `mask` grown by `reach` pixels each way: each pixel takes the most cover near it.
fn spread(mask: &[f32], w: usize, h: usize, reach: usize) -> Vec<f32> {
    let across: Vec<f32> = (0..w * h).map(|i| (i % w).saturating_sub(reach)..=(i % w + reach).min(w - 1)).zip(0..).map(|(xs, i)| xs.map(|x| mask[i / w * w + x]).fold(0.0, f32::max)).collect();
    (0..w * h).map(|i| ((i / w).saturating_sub(reach)..=(i / w + reach).min(h - 1)).map(|y| across[y * w + i % w]).fold(0.0, f32::max)).collect()
}

/// `mask` blurred by `reach` pixels each way.
fn soften(mask: &[f32], w: usize, h: usize, reach: usize) -> Vec<f32> {
    let mean = |values: &mut dyn Iterator<Item = f32>| {
        let (sum, count) = values.fold((0.0, 0.0), |(s, n), v| (s + v, n + 1.0));
        sum / count
    };
    let across: Vec<f32> = (0..w * h).map(|i| mean(&mut ((i % w).saturating_sub(reach)..=(i % w + reach).min(w - 1)).map(|x| mask[i / w * w + x]))).collect();
    (0..w * h).map(|i| mean(&mut ((i / w).saturating_sub(reach)..=(i / w + reach).min(h - 1)).map(|y| across[y * w + i % w]))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_runs_through_its_points_without_overshooting() {
        let straight = Curve::default();
        assert!((straight.at(0.3) - 0.3).abs() < 1e-5);
        let lifted = Curve(vec![[0.25, 0.4], [0.75, 0.8]]);
        assert!((lifted.at(0.25) - 0.4).abs() < 1e-5 && (lifted.at(0.75) - 0.8).abs() < 1e-5);
        let samples: Vec<f32> = (0..=100).map(|i| lifted.at(i as f32 / 100.0)).collect();
        assert!(samples.windows(2).all(|w| w[1] >= w[0] - 1e-6), "rising points give a rising curve");
        let flat_top = Curve(vec![[0.5, 1.0]]);
        assert!((0..=100).all(|i| flat_top.at(i as f32 / 100.0) <= 1.0));
        assert!((flat_top.at(0.8) - 1.0).abs() < 1e-5, "it stays at the top rather than bulging past it");
    }

    #[test]
    fn an_aces_project_grades_in_acescct_and_shows_through_the_output_transform() {
        assert!((acescct_encode(0.18) - 0.4136).abs() < 1e-3);
        assert!((acescct_decode(acescct_encode(0.18)) - 0.18).abs() < 1e-5);
        assert!((acescct_decode(acescct_encode(0.001)) - 0.001).abs() < 1e-6, "the toe is linear and turns back too");
        let grey = SourceColour::SLog3.aces_table().sample([420.0 / 1023.0; 3]);
        assert!(grey.iter().all(|v| (v - 0.4136).abs() < 0.01), "S-Log3 grey is ACEScct grey: {grey:?}");
        let shown = aces_view([0.4136; 3]);
        assert!(shown.iter().all(|v| (v - shown[0]).abs() < 0.01 && *v > 0.3 && *v < 0.55), "grey stays grey and mid: {shown:?}");
        let bright = aces_view([acescct_encode(16.0); 3]);
        assert!(bright.iter().all(|v| *v > 0.95 && *v <= 1.0), "highlights roll toward white: {bright:?}");
        let table = aces_view_table();
        assert!(table.sample([0.4136; 3]).iter().zip(shown).all(|(a, b)| (a - b).abs() < 0.01));
    }

    #[test]
    fn log_and_hdr_grey_and_white_land_where_rec709_puts_them() {
        let grey = 0.18f32.powf(1.0 / 2.4);
        for (space, code) in [(SourceColour::SLog3, 420.0 / 1023.0), (SourceColour::VLog, 0.423), (SourceColour::LogC3, 0.391)] {
            let shown = space.to_display([code; 3]);
            assert!(shown.iter().all(|v| (v - grey).abs() < 0.01), "{space:?}: {shown:?}");
        }
        let white = SourceColour::Pq.to_display([0.5844; 3]);
        assert!(white.iter().all(|v| (v - 0.936).abs() < 0.01), "203 nits is diffuse white: {white:?}");
        let peak = SourceColour::Pq.to_display([1.0; 3]);
        assert!(peak.iter().all(|v| *v <= 1.0 && *v > 0.99), "highlights roll off below the top: {peak:?}");
        assert_eq!(SourceColour::Rec709.to_display([0.2, 0.5, 0.9]), [0.2, 0.5, 0.9]);
        let hlg = SourceColour::Hlg.to_display([0.75; 3]);
        assert!(hlg.iter().all(|v| (v - 0.936).abs() < 0.03), "75% HLG is diffuse white: {hlg:?}");
    }

    #[test]
    fn steady_parts_settle_and_moving_ones_do_not() {
        let previous = [100u8, 100, 100, 100];
        let mut current = [104u8, 96, 200, 100];
        steady(&previous, &mut current, 1.0);
        assert!(current[0] < 103 && current[1] > 97, "small flicker is pulled back: {current:?}");
        assert_eq!(current[2], 200, "a real change is kept");
        assert_eq!(current[3], 100);
        let mut untouched = [104u8, 96, 200, 100];
        steady(&previous, &mut untouched, 0.0);
        assert_eq!(untouched, [104, 96, 200, 100]);
    }

    #[test]
    fn a_tracked_window_moves_along_its_path() {
        let node = Node { window: Some(Window { x: 0.5, y: 0.5, ..Window::default() }), tracked: vec![[1.0, 0.0, 0.0], [2.0, 0.2, -0.1]], ..Node::default() };
        let at = |t: f32| node.window_at(t).map(|w| ((w.x * 100.0).round(), (w.y * 100.0).round()));
        assert_eq!(at(0.0), Some((50.0, 50.0)), "before the path it waits at its start");
        assert_eq!(at(1.5), Some((60.0, 45.0)));
        assert_eq!(at(9.0), Some((70.0, 40.0)), "after it, at its end");
        assert_eq!(Node::default().window_at(1.0), None);
    }

    #[test]
    fn wheels_push_their_tones() {
        let neutral = Wheels::default();
        assert_eq!(neutral.apply([0.2, 0.5, 0.9]), [0.2, 0.5, 0.9]);
        let warm = Wheels { gain: [0.2, 0.0, -0.2], ..Wheels::default() };
        let c = warm.apply([0.5, 0.5, 0.5]);
        assert!(c[0] > 0.55 && (c[1] - 0.5).abs() < 1e-6 && c[2] < 0.45);
        let lifted = Wheels { lift: [0.2; 3], ..Wheels::default() };
        assert!(lifted.apply([0.0; 3])[0] > 0.15 && lifted.apply([1.0; 3])[0] > 0.999, "lift raises black, not white");
        let brighter = Wheels { gamma: [0.5; 3], ..Wheels::default() };
        assert!(brighter.apply([0.5; 3])[0] > 0.55 && brighter.apply([1.0; 3])[0] > 0.999);
    }

    #[test]
    fn a_baked_tone_is_its_table_then_its_wheels_then_its_curves() {
        let invert = Lut { size: 2, rgb: (0..8).map(|i| [1.0 - (i & 1) as f32, 1.0 - (i >> 1 & 1) as f32, 1.0 - (i >> 2 & 1) as f32]).collect() };
        let tone = Tone { wheels: Wheels { gain: [-0.5, 0.0, 0.0], ..Wheels::default() }, curves: Curves { blue: Curve(vec![[0.5, 0.25]]), ..Curves::default() } };
        let baked = tone.baked(Some(&invert), 1.0);
        let c = baked.sample([0.0, 0.0, 0.5]);
        assert!((c[0] - 0.5).abs() < 0.01, "inverted to 1, then halved: {c:?}");
        assert!((c[1] - 1.0).abs() < 0.01);
        assert!((c[2] - 0.25).abs() < 0.01, "inverted to 0.5, then the blue curve: {c:?}");
        let untouched = Tone::default().baked(None, 1.0);
        let c = untouched.sample([0.3, 0.6, 0.9]);
        assert!(c.iter().zip([0.3, 0.6, 0.9]).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn text_comes_on_and_goes_off_with_its_motions() {
        let text = TextOverlay { text: "Hello".into(), motion_in: TextMotion::Typewriter, motion_out: TextMotion::Rise, motion_secs: 1.0, ..TextOverlay::default() };
        assert_eq!(text.at(0.5, 10.0).text, "Hel");
        let leaving = text.at(9.5, 10.0);
        assert_eq!((leaving.text.as_str(), leaving.opacity), ("Hello", 0.5));
        assert!(leaving.y > text.y);
        assert_eq!(text.at(5.0, 10.0), text);
    }

    #[test]
    fn an_outline_and_a_shadow_draw_around_the_text() {
        let blank = vec![40u8; 960 * 540 * 4];
        let plain = TextOverlay { text: "I".into(), bg_color: None, y: 0.5, ..TextOverlay::default() };
        let styled = TextOverlay { outline: Some([255, 0, 0, 255]), outline_width: 6.0, shadow: true, ..plain.clone() };
        let (mut a, mut b) = (blank.clone(), blank.clone());
        composite_text(&mut a, 960, 540, &plain);
        composite_text(&mut b, 960, 540, &styled);
        let red = |px: &[u8]| px.chunks_exact(4).filter(|p| p[0] > 150 && p[1] < 80).count();
        let changed = |px: &[u8]| px.chunks_exact(4).filter(|p| p[0] != 40).count();
        assert_eq!(red(&a), 0);
        assert!(red(&b) > 50, "a red ring around the letter");
        assert!(changed(&b) > changed(&a));
    }

    #[test]
    fn a_cube_file_is_read_red_first() {
        let cube = "TITLE \"half\"\n# a comment\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\n0 0 0\n0.5 0 0\n0 0.5 0\n0.5 0.5 0\n0 0 0.5\n0.5 0 0.5\n0 0.5 0.5\n0.5 0.5 0.5\n";
        let lut = Lut::parse_cube(cube).unwrap();
        assert_eq!((lut.size, lut.rgb[1], lut.rgb[7]), (2, [0.5, 0.0, 0.0], [0.5, 0.5, 0.5]));
        let ramp = Lut::parse_cube("LUT_1D_SIZE 2\n0 0 0\n0.5 1 1\n").unwrap();
        assert!(ramp.sample([1.0, 0.5, 0.0]).iter().zip([0.5, 0.5, 0.0]).all(|(a, b)| (a - b).abs() < 1e-5), "a 1D table, a curve per channel");
        assert!(Lut::parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err());
    }

    #[test]
    fn other_table_formats_read_to_the_same_colours() {
        let mut three_dl = String::from("0 1023\n");
        for r in 0..2 {
            for g in 0..2 {
                for b in 0..2 {
                    three_dl += &format!("{} {} {}\n", 4095 * r, 4095 * g / 2, 4095 * b);
                }
            }
        }
        let lut = Lut::parse_3dl(&three_dl).unwrap();
        assert_eq!(lut.size, 2);
        assert!(lut.sample([1.0, 1.0, 0.0]).iter().zip([1.0, 0.5, 0.0]).all(|(a, b)| (a - b).abs() < 1e-3), "blue fastest, 12 bits: {:?}", lut.sample([1.0, 1.0, 0.0]));

        let mut spi = String::from("SPILUT 1.0\n3 3\n2 2 2\n");
        for i in 0..8 {
            let (r, g, b) = (i & 1, i >> 1 & 1, i >> 2 & 1);
            spi += &format!("{r} {g} {b} {} {} {}\n", 1 - r, 1 - g, 1 - b);
        }
        assert_eq!(Lut::parse_spi3d(&spi).unwrap().sample([1.0, 0.0, 0.0]), [0.0, 1.0, 1.0]);

        let csp = "CSPLUTV100\n3D\n\n2\n0 1\n0 1\n2\n0 1\n0 1\n2\n0 1\n0 1\n\n2 2 2\n0 0 0\n0.5 0 0\n0 1 0\n0.5 1 0\n0 0 1\n0.5 0 1\n0 1 1\n0.5 1 1\n";
        let lut = Lut::parse_csp(csp).unwrap();
        assert!(lut.sample([1.0, 1.0, 1.0]).iter().zip([0.5, 1.0, 1.0]).all(|(a, b)| (a - b).abs() < 1e-3));

        let spi1d = "Version 1\nFrom 0.0 1.0\nLength 3\nComponents 1\n{\n0.0\n0.25\n1.0\n}\n";
        let curve = Lut::parse_spi1d(spi1d).unwrap();
        assert!((curve.sample([0.5, 0.5, 0.5])[1] - 0.25).abs() < 1e-3);
        assert!(Lut::parse_3dl("hello").is_err() && Lut::parse_csp("3D").is_err());
    }

    #[test]
    fn fades_show_less_of_a_clip_at_its_ends() {
        let fades = Effects { fade_in: 2.0, fade_out: 1.0, ..Default::default() };
        assert_eq!((fades.fade_at(0.0, 5.0), fades.fade_at(1.0, 5.0), fades.fade_at(3.0, 5.0), fades.fade_at(4.5, 5.0)), (0.0, 0.5, 1.0, 0.5));
    }

    #[test]
    fn a_dip_takes_the_last_seconds_of_a_clip_to_its_colour() {
        let white = Effects { dip: Some(Dip { colour: DipColour::White, secs: 2.0 }), ..Default::default() };
        assert_eq!((white.dip_at(1.0, 5.0), white.dip_at(3.0, 5.0)), (None, None), "nothing before its last two seconds");
        assert_eq!((white.dip_at(4.0, 5.0), white.dip_at(5.0, 5.0)), (Some(([1.0; 3], 0.5)), Some(([1.0; 3], 1.0))));
        let black = Effects { dip: Some(Dip { colour: DipColour::Black, secs: 1.0 }), ..Default::default() };
        assert_eq!(black.dip_at(1.75, 2.0), Some(([0.0; 3], 0.75)));
        assert!(Effects::default().dip_at(2.0, 2.0).is_none() && Effects::default().is_neutral() && !black.is_neutral());
    }

    #[test]
    fn composite_text_draws_non_zero_pixels() {
        let mut canvas = vec![0u8; 320 * 180 * 4];
        for p in canvas.chunks_exact_mut(4) {
            p[3] = 255;
        }
        let overlay = TextOverlay { text: "Kaleido".into(), bg_color: None, ..Default::default() };
        composite_text(&mut canvas, 320, 180, &overlay);
        let lit = canvas.chunks_exact(4).filter(|p| p[0] > 30 || p[1] > 30 || p[2] > 30).count();
        assert!(lit > 20, "expected rendered text pixels, found {lit}");
    }
}
