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
}

impl Effects {
    pub fn is_neutral(&self) -> bool {
        !self.changes_pixels() && self.fade_in < 1e-4 && self.fade_out < 1e-4
    }

    fn changes_pixels(&self) -> bool {
        self.grayscale || self.sepia || self.vignette >= 1e-4 || self.blur >= 0.25 || self.sharpen >= 1e-4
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
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&mut width, &mut height)?;
        let source: IWICBitmapSource = if let Some((max_w, max_h)) = max_size {
            let scale = (max_w as f64 / width.max(1) as f64).min(max_h as f64 / height.max(1) as f64).min(1.0);
            if scale < 1.0 {
                let tw = ((width as f64 * scale).round() as u32).max(1);
                let th = ((height as f64 * scale).round() as u32).max(1);
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&converter, tw, th, WICBitmapInterpolationModeFant)?;
                width = tw;
                height = th;
                scaler.cast()?
            } else {
                converter.cast()?
            }
        } else {
            converter.cast()?
        };
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        source.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
        Ok((width as usize, height as usize, rgba))
    }
}

/// Applies color correction and visual effects in place to an RGBA buffer.
pub fn apply_grade_and_effects(
    rgba: &mut [u8],
    w: usize,
    h: usize,
    grade: &ColorGrade,
    fx: &Effects,
) {
    if rgba.len() < w * h * 4 || (grade.is_neutral() && !fx.changes_pixels()) {
        return;
    }

    if fx.blur >= 0.5 {
        let radius = (fx.blur.round() as usize).clamp(1, 12);
        box_blur_rgba(rgba, w, h, radius);
    } else if fx.sharpen > 1e-3 {
        let mut blurred = rgba.to_vec();
        box_blur_rgba(&mut blurred, w, h, 1);
        let amount = fx.sharpen * 1.6;
        for (p, b) in rgba.chunks_exact_mut(4).zip(blurred.chunks_exact(4)) {
            for c in 0..3 {
                let v = p[c] as f32 + (p[c] as f32 - b[c] as f32) * amount;
                p[c] = v.clamp(0.0, 255.0) as u8;
            }
        }
    }

    let exp_mul = 2.0f32.powf(grade.exposure);
    let contrast_mul = 1.0 + grade.contrast;
    let bright_add = grade.brightness * 0.5;
    let sat_mul = (1.0 + grade.saturation).max(0.0);
    let temp_r = 1.0 + grade.temperature * 0.18;
    let temp_b = 1.0 - grade.temperature * 0.18;
    let has_vignette = fx.vignette > 1e-4;
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;

    for y in 0..h {
        let ny = (y as f32 + 0.5) * inv_h * 2.0 - 1.0;
        let ny2 = ny * ny;
        let row = y * w * 4;
        for x in 0..w {
            let i = row + x * 4;
            let mut r = rgba[i] as f32 / 255.0;
            let mut g = rgba[i + 1] as f32 / 255.0;
            let mut b = rgba[i + 2] as f32 / 255.0;

            r = ((r * exp_mul - 0.5) * contrast_mul + 0.5 + bright_add) * temp_r;
            g = (g * exp_mul - 0.5) * contrast_mul + 0.5 + bright_add;
            b = ((b * exp_mul - 0.5) * contrast_mul + 0.5 + bright_add) * temp_b;

            if (sat_mul - 1.0).abs() > 1e-4 {
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                r = luma + (r - luma) * sat_mul;
                g = luma + (g - luma) * sat_mul;
                b = luma + (b - luma) * sat_mul;
            }

            if fx.grayscale {
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                (r, g, b) = (luma, luma, luma);
            }
            if fx.sepia {
                let sr = (r * 0.393 + g * 0.769 + b * 0.189).min(1.0);
                let sg = (r * 0.349 + g * 0.686 + b * 0.168).min(1.0);
                let sb = (r * 0.272 + g * 0.534 + b * 0.131).min(1.0);
                (r, g, b) = (sr, sg, sb);
            }
            if has_vignette {
                let nx = (x as f32 + 0.5) * inv_w * 2.0 - 1.0;
                let dist2 = (nx * nx + ny2) * 0.5;
                let vig = (1.0 - dist2 * fx.vignette * 1.15).clamp(0.0, 1.0);
                r *= vig;
                g *= vig;
                b *= vig;
            }

            rgba[i] = (r.clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 2] = (b.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
}

/// Separable horizontal + vertical box blur on RGBA pixels.
fn box_blur_rgba(rgba: &mut [u8], w: usize, h: usize, radius: usize) {
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut temp = vec![0u8; w * h * 4];
    let diam = (radius * 2 + 1) as u32;
    for y in 0..h {
        let row = y * w;
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for dx in -(radius as isize)..=(radius as isize) {
            let sx = dx.clamp(0, (w - 1) as isize) as usize;
            let i = (row + sx) * 4;
            sr += rgba[i] as u32;
            sg += rgba[i + 1] as u32;
            sb += rgba[i + 2] as u32;
        }
        for x in 0..w {
            let o = (row + x) * 4;
            temp[o] = (sr / diam) as u8;
            temp[o + 1] = (sg / diam) as u8;
            temp[o + 2] = (sb / diam) as u8;
            temp[o + 3] = 255;
            let add_x = (x + radius + 1).min(w - 1);
            let sub_x = x.saturating_sub(radius);
            let ia = (row + add_x) * 4;
            let is = (row + sub_x) * 4;
            sr = sr + rgba[ia] as u32 - rgba[is] as u32;
            sg = sg + rgba[ia + 1] as u32 - rgba[is + 1] as u32;
            sb = sb + rgba[ia + 2] as u32 - rgba[is + 2] as u32;
        }
    }
    for x in 0..w {
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for dy in -(radius as isize)..=(radius as isize) {
            let sy = dy.clamp(0, (h - 1) as isize) as usize;
            let i = (sy * w + x) * 4;
            sr += temp[i] as u32;
            sg += temp[i + 1] as u32;
            sb += temp[i + 2] as u32;
        }
        for y in 0..h {
            let o = (y * w + x) * 4;
            rgba[o] = (sr / diam) as u8;
            rgba[o + 1] = (sg / diam) as u8;
            rgba[o + 2] = (sb / diam) as u8;
            let add_y = (y + radius + 1).min(h - 1);
            let sub_y = y.saturating_sub(radius);
            let ia = (add_y * w + x) * 4;
            let is = (sub_y * w + x) * 4;
            sr = sr + temp[ia] as u32 - temp[is] as u32;
            sg = sg + temp[ia + 1] as u32 - temp[is + 1] as u32;
            sb = sb + temp[ia + 2] as u32 - temp[is + 2] as u32;
        }
    }
}

/// Renders a `TextOverlay` onto an RGBA canvas using GDI Segoe UI.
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
    fn color_grade_and_effects_modify_pixels() {
        let buf = vec![100, 150, 200, 255, 100, 150, 200, 255, 100, 150, 200, 255, 100, 150, 200, 255];
        let mut gray = buf.clone();
        apply_grade_and_effects(&mut gray, 2, 2, &ColorGrade::default(), &Effects { grayscale: true, ..Default::default() });
        assert_eq!(gray[0], gray[1]);
        assert_eq!(gray[1], gray[2]);

        let mut bright = buf.clone();
        apply_grade_and_effects(&mut bright, 2, 2, &ColorGrade { brightness: 0.5, ..Default::default() }, &Effects::default());
        assert!(bright[0] > buf[0]);

        let fades = Effects { fade_in: 2.0, fade_out: 1.0, ..Default::default() };
        assert_eq!((fades.fade_at(0.0, 5.0), fades.fade_at(1.0, 5.0), fades.fade_at(3.0, 5.0), fades.fade_at(4.5, 5.0)), (0.0, 0.5, 1.0, 0.5));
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
