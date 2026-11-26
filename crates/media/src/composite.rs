//! Compositing as a graph of nodes, as Fusion does it: sources (the clip's own picture,
//! a solid colour, another file), operations on one picture (transform, blur, glow,
//! grade, key, mask) and merges of two, wired together, one of them the output. The
//! graph is worked out on the processor for each frame, at the clip's picture size,
//! and its output goes on as the clip's picture.
use crate::fx::{Blend, ColorGrade, Keyer, Window, WindowShape};
use std::{collections::HashMap, path::PathBuf};

/// What a node does.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum NodeKind {
    /// The clip's own picture, after its plugin effects.
    Clip,
    /// One colour, straight RGBA from 0 to 1.
    Solid { colour: [f32; 4] },
    /// A photo or video file's picture at the clip's time.
    Media { path: PathBuf },
    /// Moved by `x` and `y` (parts of the picture from its middle), scaled about its
    /// middle and turned by `rotation` degrees.
    Transform { x: f32, y: f32, scale: f32, rotation: f32 },
    Blur { radius: f32 },
    /// Its blurred bright parts added back over it.
    Glow { radius: f32, strength: f32 },
    Grade(ColorGrade),
    Key(Keyer),
    Mask(Window),
    /// The first input over the second, by `blend`, at `opacity`.
    Merge { blend: Blend, opacity: f32 },
}

impl NodeKind {
    pub fn inputs(&self) -> usize {
        match self {
            NodeKind::Clip | NodeKind::Solid { .. } | NodeKind::Media { .. } => 0,
            NodeKind::Merge { .. } => 2,
            _ => 1,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            NodeKind::Clip => "Clip",
            NodeKind::Solid { .. } => "Solid",
            NodeKind::Media { .. } => "Media",
            NodeKind::Transform { .. } => "Transform",
            NodeKind::Blur { .. } => "Blur",
            NodeKind::Glow { .. } => "Glow",
            NodeKind::Grade(_) => "Grade",
            NodeKind::Key(_) => "Key",
            NodeKind::Mask(_) => "Mask",
            NodeKind::Merge { .. } => "Merge",
        }
    }

    /// The nodes a user can add, as they start.
    pub fn palette() -> Vec<NodeKind> {
        vec![
            NodeKind::Solid { colour: [0.0, 0.0, 0.0, 1.0] },
            NodeKind::Transform { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0 },
            NodeKind::Blur { radius: 8.0 },
            NodeKind::Glow { radius: 12.0, strength: 0.6 },
            NodeKind::Grade(ColorGrade::default()),
            NodeKind::Key(Keyer::default()),
            NodeKind::Mask(Window::default()),
            NodeKind::Merge { blend: Blend::Normal, opacity: 1.0 },
        ]
    }
}

/// A node in a graph: what it does, which nodes feed its inputs, and where it sits in
/// the editor.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GraphNode {
    pub id: u32,
    pub kind: NodeKind,
    pub inputs: Vec<Option<u32>>,
    pub pos: [f32; 2],
}

/// A clip's compositing graph and which node is its output.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub output: u32,
}

impl Default for Graph {
    fn default() -> Self {
        Graph { nodes: vec![GraphNode { id: 0, kind: NodeKind::Clip, inputs: Vec::new(), pos: [20.0, 40.0] }], output: 0 }
    }
}

/// A picture being composited: straight RGBA from 0 to 1.
#[derive(Clone)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<f32>,
}

impl Picture {
    pub fn from_bytes(width: usize, height: usize, rgba: &[u8]) -> Picture {
        Picture { width, height, rgba: rgba.iter().map(|v| f32::from(*v) / 255.0).collect() }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.rgba.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
    }

    fn blank(width: usize, height: usize) -> Picture {
        Picture { width, height, rgba: vec![0.0; width * height * 4] }
    }

    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        if x < -0.5 || y < -0.5 || x > self.width as f32 - 0.5 || y > self.height as f32 - 0.5 {
            return [0.0; 4];
        }
        let (x, y) = (x.clamp(0.0, (self.width - 1) as f32), y.clamp(0.0, (self.height - 1) as f32));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| &self.rgba[(y * self.width + x) * 4..][..4];
        std::array::from_fn(|k| {
            let top = at(x0, y0)[k] + (at(x1, y0)[k] - at(x0, y0)[k]) * tx;
            top + (at(x0, y1)[k] + (at(x1, y1)[k] - at(x0, y1)[k]) * tx - top) * ty
        })
    }
}

/// How much of the picture point `u`, `v` (parts of it) a window takes, as the shader
/// works it out.
pub fn window_amount(w: &Window, u: f32, v: f32) -> f32 {
    let (s, c) = w.rotation.to_radians().sin_cos();
    let (dx, dy) = (u - w.x, v - w.y);
    let (qx, qy) = ((dx * c + dy * s) / w.width.max(1e-3), (-dx * s + dy * c) / w.height.max(1e-3));
    let d = if w.shape == WindowShape::Rectangle { qx.abs().max(qy.abs()) } else { (qx * qx + qy * qy).sqrt() };
    let edge = w.soft.clamp(0.0, 1.0);
    let t = ((d - (1.0 - edge)) / (edge + 1e-3)).clamp(0.0, 1.0);
    let inside = 1.0 - t * t * (3.0 - 2.0 * t);
    if w.invert { 1.0 - inside } else { inside }
}

fn blurred(p: &Picture, radius: f32) -> Picture {
    let r = radius.round().max(0.0) as isize;
    if r == 0 {
        return p.clone();
    }
    let (w, h) = (p.width as isize, p.height as isize);
    let mut pre: Vec<f32> = p.rgba.chunks_exact(4).flat_map(|c| [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]).collect();
    for _ in 0..3 {
        for horizontal in [true, false] {
            let mut out = vec![0.0f32; pre.len()];
            let (lines, along) = if horizontal { (h, w) } else { (w, h) };
            for line in 0..lines {
                let index = |i: isize| (if horizontal { line * w + i.clamp(0, w - 1) } else { i.clamp(0, h - 1) * w + line }) as usize * 4;
                let mut sum = [0.0f32; 4];
                for i in -r..=r {
                    let at = index(i);
                    (0..4).for_each(|k| sum[k] += pre[at + k]);
                }
                for i in 0..along {
                    let at = index(i);
                    (0..4).for_each(|k| out[at + k] = sum[k] / (2 * r + 1) as f32);
                    let (gone, come) = (index(i - r), index(i + r + 1));
                    (0..4).for_each(|k| sum[k] += pre[come + k] - pre[gone + k]);
                }
            }
            pre = out;
        }
    }
    let rgba = pre.chunks_exact(4).flat_map(|c| if c[3] > 1e-6 { [c[0] / c[3], c[1] / c[3], c[2] / c[3], c[3]] } else { [0.0; 4] }).collect();
    Picture { width: p.width, height: p.height, rgba }
}

fn graded(p: &Picture, g: &ColorGrade) -> Picture {
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let mut out = p.clone();
    for px in out.rgba.chunks_exact_mut(4) {
        let mut c = [px[0], px[1], px[2]].map(|v| (v * 2f32.powf(g.exposure) - 0.5) * (1.0 + g.contrast) + 0.5 + g.brightness * 0.5);
        c[0] *= 1.0 + g.temperature * 0.18;
        c[2] *= 1.0 - g.temperature * 0.18;
        let y = luma(c);
        let sat = (1.0 + g.saturation).max(0.0);
        for k in 0..3 {
            px[k] = (y + (c[k] - y) * sat).clamp(0.0, 1.0);
        }
    }
    out
}

fn merged(fg: &Picture, bg: &Picture, blend: Blend, opacity: f32) -> Picture {
    let mut out = bg.clone();
    for (o, f) in out.rgba.chunks_exact_mut(4).zip(fg.rgba.chunks_exact(4)) {
        let a = f[3] * opacity.clamp(0.0, 1.0);
        let mix = |b: f32, s: f32| match blend {
            Blend::Normal => s,
            Blend::Add => (b + s).min(1.0),
            Blend::Screen => 1.0 - (1.0 - b) * (1.0 - s),
            Blend::Multiply => b * s,
        };
        let out_a = a + o[3] * (1.0 - a);
        for k in 0..3 {
            let over = mix(o[k], f[k]) * a + o[k] * o[3] * (1.0 - a);
            o[k] = if out_a > 1e-6 { over / out_a } else { 0.0 };
        }
        o[3] = out_a;
    }
    out
}

impl Graph {
    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The next id a new node takes.
    pub fn next_id(&self) -> u32 {
        self.nodes.iter().map(|n| n.id + 1).max().unwrap_or(0)
    }

    /// Whether wiring `from`'s output into `to` would make a loop.
    pub fn would_loop(&self, from: u32, to: u32) -> bool {
        let mut seen = vec![from];
        let mut i = 0;
        while let Some(&at) = seen.get(i) {
            if at == to {
                return true;
            }
            if let Some(node) = self.node(at) {
                let fresh: Vec<u32> = node.inputs.iter().flatten().copied().filter(|n| !seen.contains(n)).collect();
                seen.extend(fresh);
            }
            i += 1;
        }
        false
    }

    /// The output node's picture: worked out from `clip` (the clip's own picture),
    /// with `media` giving a file's picture, scaled to the clip's size, at its time.
    pub fn evaluate(&self, clip: &Picture, media: &mut dyn FnMut(&std::path::Path) -> Option<Picture>) -> Picture {
        let mut done: HashMap<u32, Picture> = HashMap::new();
        self.work(self.output, clip, media, &mut done, 0)
    }

    fn work(&self, id: u32, clip: &Picture, media: &mut dyn FnMut(&std::path::Path) -> Option<Picture>, done: &mut HashMap<u32, Picture>, depth: usize) -> Picture {
        if let Some(p) = done.get(&id) {
            return p.clone();
        }
        let (w, h) = (clip.width, clip.height);
        let Some(node) = self.node(id).filter(|_| depth < 64) else { return Picture::blank(w, h) };
        let mut input = |n: usize, done: &mut HashMap<u32, Picture>| match node.inputs.get(n).copied().flatten() {
            Some(from) => self.work(from, clip, media, done, depth + 1),
            None => Picture::blank(w, h),
        };
        let made = match &node.kind {
            NodeKind::Clip => clip.clone(),
            NodeKind::Solid { colour } => Picture { width: w, height: h, rgba: colour.repeat(w * h) },
            NodeKind::Media { path } => media(path).filter(|p| p.width == w && p.height == h).unwrap_or_else(|| Picture::blank(w, h)),
            NodeKind::Transform { x, y, scale, rotation } => {
                let from = input(0, done);
                let (s, c) = (-rotation.to_radians()).sin_cos();
                let mut out = Picture::blank(w, h);
                let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
                for py in 0..h {
                    for px in 0..w {
                        let (dx, dy) = (px as f32 - cx - x * w as f32, py as f32 - cy - y * h as f32);
                        let (ux, uy) = ((dx * c - dy * s) / scale.max(1e-3) + cx, (dx * s + dy * c) / scale.max(1e-3) + cy);
                        out.rgba[(py * w + px) * 4..][..4].copy_from_slice(&from.sample(ux, uy));
                    }
                }
                out
            }
            NodeKind::Blur { radius } => blurred(&input(0, done), *radius),
            NodeKind::Glow { radius, strength } => {
                let from = input(0, done);
                let mut bright = from.clone();
                for px in bright.rgba.chunks_exact_mut(4) {
                    let y = 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
                    let keep = ((y - 0.6) / 0.4).clamp(0.0, 1.0);
                    px[3] *= keep;
                }
                merged(&blurred(&bright, *radius), &from, Blend::Add, *strength)
            }
            NodeKind::Grade(g) => graded(&input(0, done), g),
            NodeKind::Key(k) => {
                let mut out = input(0, done);
                for px in out.rgba.chunks_exact_mut(4) {
                    px[3] *= k.matte([px[0], px[1], px[2]]);
                }
                out
            }
            NodeKind::Mask(window) => {
                let mut out = input(0, done);
                for py in 0..h {
                    for px in 0..w {
                        out.rgba[(py * w + px) * 4 + 3] *= window_amount(window, (px as f32 + 0.5) / w as f32, (py as f32 + 0.5) / h as f32);
                    }
                }
                out
            }
            NodeKind::Merge { blend, opacity } => {
                let fg = input(0, done);
                let bg = input(1, done);
                merged(&fg, &bg, *blend, *opacity)
            }
        };
        done.insert(id, made.clone());
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(nodes: Vec<(u32, NodeKind, Vec<Option<u32>>)>, output: u32) -> Graph {
        Graph { nodes: nodes.into_iter().map(|(id, kind, inputs)| GraphNode { id, kind, inputs, pos: [0.0, 0.0] }).collect(), output }
    }

    #[test]
    fn a_keyed_clip_is_merged_over_a_solid() {
        let mut bytes = Vec::new();
        for x in 0..8 {
            bytes.extend(if x < 4 { [26u8, 191, 51, 255] } else { [230, 200, 170, 255] });
        }
        let clip = Picture::from_bytes(8, 1, &bytes);
        let g = graph(
            vec![
                (0, NodeKind::Clip, vec![]),
                (1, NodeKind::Key(Keyer::default()), vec![Some(0)]),
                (2, NodeKind::Solid { colour: [1.0, 0.0, 0.0, 1.0] }, vec![]),
                (3, NodeKind::Merge { blend: Blend::Normal, opacity: 1.0 }, vec![Some(1), Some(2)]),
            ],
            3,
        );
        let out = g.evaluate(&clip, &mut |_| None).to_bytes();
        assert_eq!(&out[..4], [255, 0, 0, 255], "the green screen shows the red under it");
        assert_eq!(&out[28..32], [230, 200, 170, 255], "the rest of the clip stays over it");
        assert!(g.would_loop(3, 1) && !g.would_loop(0, 3), "wiring the merge back into the key would loop");
    }

    #[test]
    fn transforms_blurs_and_masks_do_what_they_say() {
        let mut bytes = vec![0u8; 16 * 16 * 4];
        for y in 6..10 {
            for x in 6..10 {
                bytes[(y * 16 + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let clip = Picture::from_bytes(16, 16, &bytes);
        let moved = graph(vec![(0, NodeKind::Clip, vec![]), (1, NodeKind::Transform { x: 0.25, y: 0.0, scale: 1.0, rotation: 0.0 }, vec![Some(0)])], 1).evaluate(&clip, &mut |_| None);
        assert!(moved.rgba[(8 * 16 + 12) * 4 + 3] > 0.9 && moved.rgba[(8 * 16 + 7) * 4 + 3] < 0.1, "moved a quarter across");
        let soft = graph(vec![(0, NodeKind::Clip, vec![]), (1, NodeKind::Blur { radius: 2.0 }, vec![Some(0)])], 1).evaluate(&clip, &mut |_| None);
        let edge = soft.rgba[(8 * 16 + 4) * 4 + 3];
        assert!(edge > 0.0 && edge < 0.5, "the square's edge spreads: {edge}");
        let round = Window { width: 0.1, height: 0.1, soft: 0.0, ..Window::default() };
        let masked = graph(vec![(0, NodeKind::Clip, vec![]), (1, NodeKind::Mask(round), vec![Some(0)])], 1).evaluate(&clip, &mut |_| None);
        assert!(masked.rgba[(8 * 16 + 8) * 4 + 3] > 0.9 && masked.rgba[(6 * 16 + 6) * 4 + 3] < 0.1);
        assert_eq!(graph(vec![(0, NodeKind::Clip, vec![]), (1, NodeKind::Blur { radius: 1.0 }, vec![None])], 1).evaluate(&clip, &mut |_| None).rgba.iter().sum::<f32>(), 0.0, "an empty input is nothing");
    }
}
