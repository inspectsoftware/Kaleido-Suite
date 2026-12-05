//! The compositor: a timeline's layers drawn on the GPU through Direct3D 11, each placed,
//! scaled, turned, faded and blended onto a canvas, over a black, white or blurred
//! background, and read back as RGBA. The preview and the export both draw with it.
use crate::fx::{Background, Blend, ColorGrade, Effects, KeyKind, Keyer, Lut, MAX_NODES, Qualifier, Transform, Window, WindowShape};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob,
            },
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16B16A16_UNORM, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC},
        },
    },
    core::{Result, s},
};

const SHADERS: &str = r"
cbuffer Layer : register(b0) { float4 m; float4 o; float4 p; float4 g0; float4 g1; float4 g2; float4 g3; float4 nodes[12]; float4 k[4]; float4 dip; };
struct Vertex { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
Vertex vs(uint id : SV_VertexID) {
    float2 c = float2((id & 1) ? 1.0 : -1.0, (id & 2) ? -1.0 : 1.0);
    Vertex v;
    v.pos = float4(m.x * c.x + m.y * c.y + o.x, m.z * c.x + m.w * c.y + o.y, 0.0, 1.0);
    v.uv = float2(c.x * 0.5 + 0.5, 0.5 - c.y * 0.5);
    return v;
}
Texture2D picture : register(t0);
Texture3D look_up : register(t1);
Texture3D node_a : register(t2);
Texture3D node_b : register(t3);
Texture3D node_c : register(t4);
Texture3D source_colour : register(t5);
SamplerState linear_clamp : register(s0);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
float node_mask(int k, float3 c, float2 uv) {
    float4 a = nodes[k * 4], b = nodes[k * 4 + 1], w = nodes[k * 4 + 2], r = nodes[k * 4 + 3];
    uint flags = (uint)b.w;
    float mask = 1.0;
    if (flags & 2) {
        float most = max(c.r, max(c.g, c.b)), least = min(c.r, min(c.g, c.b));
        float spread = most - least;
        float hue = 0.0;
        if (spread > 1e-5) {
            if (most == c.r) { hue = frac((c.g - c.b) / spread / 6.0 + 1.0); }
            else if (most == c.g) { hue = (2.0 + (c.b - c.r) / spread) / 6.0; }
            else { hue = (4.0 + (c.r - c.g) / spread) / 6.0; }
        }
        float sat = most > 1e-5 ? spread / most : 0.0;
        float luma = dot(c, LUMA);
        float soft = max(b.z, 1e-3);
        float off = abs(frac(hue - a.x + 0.5) - 0.5);
        float by_hue = a.y >= 0.5 ? 1.0 : 1.0 - smoothstep(a.y, a.y + soft, off);
        float by_sat = smoothstep(a.z - soft, a.z, sat) * (1.0 - smoothstep(a.w, a.w + soft, sat));
        float by_luma = smoothstep(b.x - soft, b.x, luma) * (1.0 - smoothstep(b.y, b.y + soft, luma));
        mask = by_hue * by_sat * by_luma;
    }
    if (flags & 4) {
        float2 q = uv - w.xy;
        float s = sin(r.x), co = cos(r.x);
        q = float2(q.x * co + q.y * s, -q.x * s + q.y * co) / max(w.zw, 1e-3);
        float d = (flags & 64) ? max(abs(q.x), abs(q.y)) : length(q);
        float inside = 1.0 - smoothstep(1.0 - r.y, 1.0 + 1e-3, d);
        mask *= (flags & 16) ? 1.0 - inside : inside;
    }
    return mask;
}
void run_node(int k, Texture3D table, float2 uv, inout float3 c, inout float3 given, inout float group, inout float shown) {
    uint flags = (uint)nodes[k * 4 + 1].w;
    if ((flags & 1) == 0) { return; }
    bool parallel = (flags & 8) != 0;
    float3 source = parallel ? given : c;
    float mask = node_mask(k, source, uv);
    if (flags & 32) { shown = mask; }
    float4 r = nodes[k * 4 + 3];
    float3 result = lerp(source, table.SampleLevel(linear_clamp, saturate(source) * r.z + r.w, 0).rgb + max(source - 1.0, 0.0), mask);
    if (parallel) { group += 1.0; c = lerp(c, result, 1.0 / group); }
    else { given = c; group = 1.0; c = result; }
}
float4 sharpened(float2 uv) {
    float4 c = picture.Sample(linear_clamp, uv);
    if (o.w > 0.0) {
        float4 sum = 0;
        float weights = 0.0;
        float spread = 0.015 + o.w * 0.12;
        [unroll] for (int dy = -2; dy <= 2; dy++) {
            [unroll] for (int dx = -2; dx <= 2; dx++) {
                float4 s = picture.Sample(linear_clamp, uv + float2(dx, dy) * g3.xy);
                float d = distance(s.rgb, c.rgb);
                float w = exp(-d * d / (2.0 * spread * spread) - (dx * dx + dy * dy) / 8.0);
                sum += s * w;
                weights += w;
            }
        }
        c = sum / weights;
    }
    if (g2.y >= 0.5) {
        float4 sum = 0;
        float2 step = g3.xy * g2.y / 2.0;
        [unroll] for (int y = -2; y <= 2; y++) {
            [unroll] for (int x = -2; x <= 2; x++) { sum += picture.Sample(linear_clamp, uv + float2(x, y) * step); }
        }
        return sum / 25.0;
    }
    if (g2.z > 0.0) {
        float4 around = (picture.Sample(linear_clamp, uv + float2(g3.x, 0)) + picture.Sample(linear_clamp, uv - float2(g3.x, 0))
            + picture.Sample(linear_clamp, uv + float2(0, g3.y)) + picture.Sample(linear_clamp, uv - float2(0, g3.y))) / 4.0;
        c.rgb += (c.rgb - around.rgb) * g2.z * 1.6;
    }
    return c;
}
float3 graded(float3 c, float2 uv) {
    if (p.z > 0.0) { c = source_colour.SampleLevel(linear_clamp, saturate(c) * p.z + p.w, 0).rgb; }
    c = (c * g0.x - 0.5) * g0.y + 0.5 + g0.z;
    c.r *= g1.x;
    c.b *= g1.y;
    c = dot(c, LUMA) + (c - dot(c, LUMA)) * g0.w;
    if (g1.z > 0.5) { c = dot(c, LUMA); }
    if (g1.w > 0.5) { c = min(float3(dot(c, float3(0.393, 0.769, 0.189)), dot(c, float3(0.349, 0.686, 0.168)), dot(c, float3(0.272, 0.534, 0.131))), 1.0); }
    c = max(c, 0.0);
    if (g2.w > 0.0) { c = lerp(c, look_up.SampleLevel(linear_clamp, saturate(c) * g3.z + g3.w, 0).rgb + max(c - 1.0, 0.0), g2.w); }
    float3 given = c;
    float group = 1.0, shown = -1.0;
    run_node(0, node_a, uv, c, given, group, shown);
    run_node(1, node_b, uv, c, given, group, shown);
    run_node(2, node_c, uv, c, given, group, shown);
    if (shown >= 0.0) { return shown; }
    if (g2.x > 0.0) {
        float2 d = uv * 2.0 - 1.0;
        c *= saturate(1.0 - dot(d, d) * 0.5 * g2.x * 1.15);
    }
    return k[1].z > 0.5 ? saturate(c) : max(c, 0.0);
}
float keyed(inout float3 c, float2 uv) {
    uint flags = (uint)k[1].y;
    float matte = 1.0;
    float luma = dot(c, LUMA);
    if (flags & 1) {
        float2 cc = float2((c.b - luma) / 1.8556, (c.r - luma) / 1.5748);
        matte = smoothstep(k[0].z, k[0].z + max(k[0].w, 1e-3), distance(cc, k[0].xy));
        float2 toward = k[0].xy / max(length(k[0].xy), 1e-5);
        cc -= toward * max(dot(cc, toward), 0.0) * k[1].x;
        float r = luma + 1.5748 * cc.y, b = luma + 1.8556 * cc.x;
        c = float3(r, (luma - 0.2126 * r - 0.0722 * b) / 0.7152, b);
    }
    if (flags & 2) {
        matte = smoothstep(k[0].z - max(k[0].w, 1e-3), k[0].z, luma);
        if (flags & 4) { matte = 1.0 - matte; }
    }
    if (flags & 8) {
        float2 q = uv - k[2].xy;
        float s = sin(k[3].x), co = cos(k[3].x);
        q = float2(q.x * co + q.y * s, -q.x * s + q.y * co) / max(k[2].zw, 1e-3);
        float d = (flags & 16) ? max(abs(q.x), abs(q.y)) : length(q);
        float inside = 1.0 - smoothstep(1.0 - k[3].y, 1.0 + 1e-3, d);
        matte *= (flags & 32) ? 1.0 - inside : inside;
    }
    return matte;
}
float4 layer(Vertex v) : SV_Target {
    float4 c = sharpened(v.uv);
    float matte = keyed(c.rgb, v.uv);
    if ((uint)k[1].y & 64) { return float4(matte, matte, matte, 1.0) * o.z; }
    float a = c.a * o.z * matte;
    return float4(lerp(graded(c.rgb, v.uv), dip.rgb, dip.a) * a, a);
}
float4 copy(Vertex v) : SV_Target {
    return picture.Sample(linear_clamp, v.uv);
}
float4 blur(Vertex v) : SV_Target {
    float2 d = p.xy;
    float4 s = picture.Sample(linear_clamp, v.uv) * 0.227027;
    s += (picture.Sample(linear_clamp, v.uv + d * 1.3846) + picture.Sample(linear_clamp, v.uv - d * 1.3846)) * 0.316216;
    s += (picture.Sample(linear_clamp, v.uv + d * 3.2308) + picture.Sample(linear_clamp, v.uv - d * 3.2308)) * 0.070270;
    return s;
}
";

pub const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// A layer's RGBA pixels: 8 bits a channel, or 16 for a source with more than 8.
#[derive(Clone, Copy)]
pub enum Pixels<'a> {
    Narrow(&'a [u8]),
    Wide(&'a [u16]),
}

impl Pixels<'_> {
    fn format(self) -> DXGI_FORMAT {
        match self {
            Pixels::Narrow(_) => DXGI_FORMAT_R8G8B8A8_UNORM,
            Pixels::Wide(_) => DXGI_FORMAT_R16G16B16A16_UNORM,
        }
    }

    fn bytes_per_pixel(self) -> usize {
        match self {
            Pixels::Narrow(_) => 4,
            Pixels::Wide(_) => 8,
        }
    }

    fn data(self) -> (*const std::ffi::c_void, usize) {
        match self {
            Pixels::Narrow(bytes) => (bytes.as_ptr().cast(), bytes.len()),
            Pixels::Wide(words) => (words.as_ptr().cast(), words.len() * 2),
        }
    }
}

/// One picture to draw: its pixels, where it goes, and how much of it shows.
pub struct Layer<'a> {
    pub pixels: Pixels<'a>,
    pub width: usize,
    pub height: usize,
    pub transform: Transform,
    /// The transform's opacity times anything else that fades the layer.
    pub opacity: f32,
    /// The part of the canvas it may draw on: left, top, right, bottom, from 0 to 1.
    pub crop: [f32; 4],
    pub look: Look<'a>,
}

/// How a layer's own pixels are changed before it is placed: colour, effects, a
/// look-up table mixed in at `lut_strength`, and the nodes after it.
#[derive(Clone, Copy, Default)]
pub struct Look<'a> {
    pub grade: ColorGrade,
    pub effects: Effects,
    pub lut: Option<(&'a Path, &'a Lut)>,
    pub lut_strength: f32,
    pub nodes: [Option<NodeLook<'a>>; MAX_NODES],
    /// The table that turns the file's colour into Rec.709 first, for log or HDR.
    pub input: Option<(&'a Path, &'a Lut)>,
    pub keyer: Option<Keyer>,
    /// The shape the layer shows inside (or outside) of.
    pub matte: Option<Window>,
    /// Draws what the keyer and the matte leave, in grey, instead of the layer.
    pub show_matte: bool,
    /// The colour the layer goes to, after its grade, and how far: RGB and an amount
    /// from 0 to 1.
    pub dip: [f32; 4],
}

/// A node as the compositor applies it: its wheels and curves as a table, where its
/// qualifier and window let them; `show_mask` draws where that is, in grey, instead.
#[derive(Clone, Copy)]
pub struct NodeLook<'a> {
    pub lut: (&'a Path, &'a Lut),
    pub qualifier: Option<Qualifier>,
    pub window: Option<Window>,
    pub parallel: bool,
    pub show_mask: bool,
}

const CONSTANTS: usize = 96;
const CLIPPED_AT_WHITE: usize = 82;

fn key_constants(look: &Look) -> [f32; 16] {
    let key = look.keyer.unwrap_or_default();
    let matte = look.matte.unwrap_or_default();
    let kind = match look.keyer.map(|k| k.kind) {
        Some(KeyKind::Chroma) => 1,
        Some(KeyKind::Luma) => 2 | (key.invert as u32) << 2,
        None => 0,
    };
    let flags = kind | (look.matte.is_some() as u32) << 3 | ((matte.shape == WindowShape::Rectangle) as u32) << 4 | (matte.invert as u32) << 5 | (look.show_matte as u32) << 6;
    let [cb, cr] = key.chroma();
    #[rustfmt::skip]
    let all = [
        cb, cr, key.tolerance, key.soft,
        key.spill, flags as f32, 0.0, 0.0,
        matte.x, matte.y, matte.width, matte.height,
        matte.rotation.to_radians(), matte.soft.clamp(0.0, 1.0), 0.0, 0.0,
    ];
    all
}

fn node_constants(node: &NodeLook) -> [f32; 16] {
    let q = node.qualifier.unwrap_or_default();
    let w = node.window.unwrap_or_default();
    let n = node.lut.1.size.max(2) as f32;
    let flags = 1 | (node.qualifier.is_some() as u32) << 1 | (node.window.is_some() as u32) << 2 | (node.parallel as u32) << 3 | (w.invert as u32) << 4 | (node.show_mask as u32) << 5 | ((w.shape == WindowShape::Rectangle) as u32) << 6;
    #[rustfmt::skip]
    let all = [
        q.hue, q.hue_width, q.saturation[0], q.saturation[1],
        q.luma[0], q.luma[1], q.soft, flags as f32,
        w.x, w.y, w.width, w.height,
        w.rotation.to_radians(), w.soft.clamp(0.0, 1.0), (n - 1.0) / n, 0.5 / n,
    ];
    all
}

fn constants(matrix: [f32; 4], offset: [f32; 2], opacity: f32, step: [f32; 2], look: &Look, texel: [f32; 2], lut_size: usize) -> [f32; CONSTANTS] {
    let input = look.input.map_or([0.0, 0.0], |(_, table)| {
        let n = table.size.max(2) as f32;
        [(n - 1.0) / n, 0.5 / n]
    });
    let (g, fx) = (&look.grade, &look.effects);
    let n = lut_size.max(2) as f32;
    let blur = if fx.blur >= 0.5 { fx.blur.round().clamp(1.0, 12.0) } else { 0.0 };
    #[rustfmt::skip]
    let all = [
        matrix[0], matrix[1], matrix[2], matrix[3],
        offset[0], offset[1], opacity, fx.denoise.clamp(0.0, 1.0),
        step[0], step[1], input[0], input[1],
        2f32.powf(g.exposure), 1.0 + g.contrast, g.brightness * 0.5, (1.0 + g.saturation).max(0.0),
        1.0 + g.temperature * 0.18, 1.0 - g.temperature * 0.18, fx.grayscale as u8 as f32, fx.sepia as u8 as f32,
        fx.vignette, blur, fx.sharpen, if look.lut.is_some() { look.lut_strength } else { 0.0 },
        texel[0], texel[1], (n - 1.0) / n, 0.5 / n,
    ];
    let mut out = [0.0; CONSTANTS];
    out[..28].copy_from_slice(&all);
    for (k, node) in look.nodes.iter().enumerate() {
        if let Some(node) = node {
            out[28 + k * 16..][..16].copy_from_slice(&node_constants(node));
        }
    }
    out[76..92].copy_from_slice(&key_constants(look));
    out[92..].copy_from_slice(&look.dip);
    out
}

struct Surface {
    size: (usize, usize),
    format: DXGI_FORMAT,
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    target: Option<ID3D11RenderTargetView>,
}

pub struct Compositor {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    layer: ID3D11PixelShader,
    blur: ID3D11PixelShader,
    copy: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    rasterizer: ID3D11RasterizerState,
    blends: [ID3D11BlendState; 4],
    constants: ID3D11Buffer,
    identity: ID3D11ShaderResourceView,
    luts: HashMap<PathBuf, (usize, ID3D11ShaderResourceView)>,
    sources: Vec<Surface>,
    canvas: Option<Surface>,
    soft: Option<[Surface; 2]>,
    outputs: Vec<(Surface, ID3D11Texture2D)>,
}

fn compile(entry: &str, target: &str) -> Result<Vec<u8>> {
    let entry = std::ffi::CString::new(entry).unwrap_or_default();
    let target = std::ffi::CString::new(target).unwrap_or_default();
    let mut code: Option<ID3DBlob> = None;
    unsafe {
        D3DCompile(SHADERS.as_ptr().cast(), SHADERS.len(), s!("compositor"), None, None, windows::core::PCSTR(entry.as_ptr().cast()), windows::core::PCSTR(target.as_ptr().cast()), 1 << 15, 0, &mut code, None)?;
        let code = code.ok_or_else(windows::core::Error::empty)?;
        Ok(std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()).to_vec())
    }
}

fn blend_state(device: &ID3D11Device, source: D3D11_BLEND, dest: D3D11_BLEND) -> Result<ID3D11BlendState> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: source,
        DestBlend: dest,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut state = None;
    unsafe { device.CreateBlendState(&desc, Some(&mut state))? };
    state.ok_or_else(windows::core::Error::empty)
}

/// Where a `width` × `height` picture goes on a `canvas`: fitted inside it at scale 1
/// (or covering it, with `cover`), then scaled, turned clockwise and moved by
/// `transform`, as the 2 × 2 matrix and offset that take the corners of the square
/// from -1 to 1 into the canvas's clip space.
pub fn placement(width: usize, height: usize, canvas: (usize, usize), transform: &Transform, cover: bool) -> ([f32; 4], [f32; 2]) {
    let (cw, ch) = (canvas.0.max(1) as f32, canvas.1.max(1) as f32);
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let fit = if cover { (cw / w).max(ch / h) } else { (cw / w).min(ch / h) };
    let (hw, hh) = (w * fit * transform.scale / 2.0, h * fit * transform.scale / 2.0);
    let (sin, cos) = transform.rotation.to_radians().sin_cos();
    let matrix = [2.0 * hw * cos / cw, 2.0 * hh * sin / cw, -2.0 * hw * sin / ch, 2.0 * hh * cos / ch];
    let offset = [2.0 * transform.x - 1.0, 1.0 - 2.0 * transform.y];
    (matrix, offset)
}

fn lut_view(device: &ID3D11Device, lut: &Lut) -> Result<ID3D11ShaderResourceView> {
    let n = lut.size as u32;
    let texels: Vec<f32> = lut.rgb.iter().flat_map(|c| [c[0], c[1], c[2], 1.0]).collect();
    let desc = D3D11_TEXTURE3D_DESC { Width: n, Height: n, Depth: n, MipLevels: 1, Format: DXGI_FORMAT_R32G32B32A32_FLOAT, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default() };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: texels.as_ptr().cast(), SysMemPitch: n * 16, SysMemSlicePitch: n * n * 16 };
    let (mut texture, mut view) = (None, None);
    unsafe {
        device.CreateTexture3D(&desc, Some(&data), Some(&mut texture))?;
        device.CreateShaderResourceView(texture.as_ref().ok_or_else(windows::core::Error::empty)?, None, Some(&mut view))?;
    }
    view.ok_or_else(windows::core::Error::empty)
}

impl Compositor {
    /// A compositor on the PC's graphics card, or on Windows' software renderer where
    /// there is none.
    pub fn new() -> Result<Self> {
        Self::on(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Self::on(D3D_DRIVER_TYPE_WARP))
    }

    /// A compositor on Windows' software renderer, which draws the same on every PC.
    pub fn software() -> Result<Self> {
        Self::on(D3D_DRIVER_TYPE_WARP)
    }

    fn on(driver: D3D_DRIVER_TYPE) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        unsafe { D3D11CreateDevice(None, driver, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))? };
        let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.ok_or_else(windows::core::Error::empty)?, context.ok_or_else(windows::core::Error::empty)?);
        let (mut vertex, mut layer, mut blur, mut copy, mut sampler, mut rasterizer, mut constants) = (None, None, None, None, None, None, None);
        unsafe {
            device.CreateVertexShader(&compile("vs", "vs_4_0")?, None, Some(&mut vertex))?;
            device.CreatePixelShader(&compile("layer", "ps_4_0")?, None, Some(&mut layer))?;
            device.CreatePixelShader(&compile("blur", "ps_4_0")?, None, Some(&mut blur))?;
            device.CreatePixelShader(&compile("copy", "ps_4_0")?, None, Some(&mut copy))?;
            let sampling = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&sampling, Some(&mut sampler))?;
            let raster = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ScissorEnable: true.into(), ..Default::default() };
            device.CreateRasterizerState(&raster, Some(&mut rasterizer))?;
            let buffer = D3D11_BUFFER_DESC { ByteWidth: (CONSTANTS * 4) as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            device.CreateBuffer(&buffer, None, Some(&mut constants))?;
        }
        let blends = [
            blend_state(&device, D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA)?,
            blend_state(&device, D3D11_BLEND_ONE, D3D11_BLEND_ONE)?,
            blend_state(&device, D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_COLOR)?,
            blend_state(&device, D3D11_BLEND_DEST_COLOR, D3D11_BLEND_INV_SRC_ALPHA)?,
        ];
        let missing = windows::core::Error::empty;
        let identity = lut_view(&device, &Lut::identity())?;
        Ok(Self {
            device,
            context,
            vertex: vertex.ok_or_else(missing)?,
            layer: layer.ok_or_else(missing)?,
            blur: blur.ok_or_else(missing)?,
            copy: copy.ok_or_else(missing)?,
            sampler: sampler.ok_or_else(missing)?,
            rasterizer: rasterizer.ok_or_else(missing)?,
            blends,
            constants: constants.ok_or_else(missing)?,
            identity,
            luts: HashMap::new(),
            sources: Vec::new(),
            canvas: None,
            soft: None,
            outputs: Vec::new(),
        })
    }

    fn surface(&self, size: (usize, usize), format: DXGI_FORMAT, target: bool) -> Result<Surface> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1) as u32,
            Height: size.1.max(1) as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | if target { D3D11_BIND_RENDER_TARGET.0 } else { 0 }) as u32,
            ..Default::default()
        };
        let (mut texture, mut view, mut rtv) = (None, None, None);
        unsafe {
            self.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.as_ref().ok_or_else(windows::core::Error::empty)?;
            self.device.CreateShaderResourceView(texture, None, Some(&mut view))?;
            if target {
                self.device.CreateRenderTargetView(texture, None, Some(&mut rtv))?;
            }
        }
        Ok(Surface { size, format, texture: texture.ok_or_else(windows::core::Error::empty)?, view: view.ok_or_else(windows::core::Error::empty)?, target: rtv })
    }

    fn readback(&self, size: (usize, usize), format: DXGI_FORMAT) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1) as u32,
            Height: size.1.max(1) as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        texture.ok_or_else(windows::core::Error::empty)
    }

    fn draw(&self, target: &Surface, source: &ID3D11ShaderResourceView, luts: [&ID3D11ShaderResourceView; 2 + MAX_NODES], shader: &ID3D11PixelShader, blend: &ID3D11BlendState, constants: [f32; CONSTANTS], crop: [f32; 4]) {
        let (w, h) = (target.size.0 as f32, target.size.1 as f32);
        let scissor = windows::Win32::Foundation::RECT { left: (crop[0] * w).round() as i32, top: (crop[1] * h).round() as i32, right: (crop[2] * w).round() as i32, bottom: (crop[3] * h).round() as i32 };
        unsafe {
            let context = &self.context;
            context.PSSetShaderResources(0, Some(&[None, None, None, None, None, None]));
            context.OMSetRenderTargets(Some(&[target.target.clone()]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w, Height: h, MaxDepth: 1.0, ..Default::default() }]));
            context.RSSetScissorRects(Some(&[scissor]));
            context.UpdateSubresource(&self.constants, 0, None, constants.as_ptr().cast(), 0, 0);
            context.PSSetShader(shader, None);
            context.OMSetBlendState(blend, None, u32::MAX);
            let [lut, a, b, c, input] = luts.map(|view| Some(view.clone()));
            context.PSSetShaderResources(0, Some(&[Some(source.clone()), lut, a, b, c, input]));
            context.Draw(4, 0);
        }
    }

    /// Draws `layers`, the first at the bottom, onto a `size` canvas over `background`,
    /// and returns its pixels as opaque RGBA. A blurred background is the bottom layer
    /// stretched to cover the canvas and blurred.
    pub fn compose(&mut self, layers: &[Layer], size: (usize, usize), background: Background) -> Result<Vec<u8>> {
        let size = self.paint(layers, size, background)?;
        let mut out = vec![0u8; size.0 * size.1 * 4];
        self.read_out(size, DXGI_FORMAT_R8G8B8A8_UNORM, 4, &mut out)?;
        for pixel in out.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(out)
    }

    /// `compose` in floating point, four floats a pixel, with what is brighter than
    /// white kept above 1 instead of clipped.
    pub fn compose_wide(&mut self, layers: &[Layer], size: (usize, usize), background: Background) -> Result<Vec<f32>> {
        let size = self.paint(layers, size, background)?;
        let mut bytes = vec![0u8; size.0 * size.1 * 16];
        self.read_out(size, DXGI_FORMAT_R32G32B32A32_FLOAT, 16, &mut bytes)?;
        let mut out: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        for pixel in out.chunks_exact_mut(4) {
            pixel[3] = 1.0;
        }
        Ok(out)
    }

    fn read_out(&mut self, size: (usize, usize), format: DXGI_FORMAT, bytes_per_pixel: usize, out: &mut [u8]) -> Result<()> {
        if !self.outputs.iter().any(|(surface, _)| surface.size == size && surface.format == format) {
            self.outputs.retain(|(surface, _)| surface.format != format);
            self.outputs.push((self.surface(size, format, true)?, self.readback(size, format)?));
        }
        let canvas = self.canvas.as_ref().ok_or_else(windows::core::Error::empty)?;
        let (target, staging) = self.outputs.iter().find(|(surface, _)| surface.size == size && surface.format == format).ok_or_else(windows::core::Error::empty)?;
        let plain = Look::default();
        let whole = constants([1.0, 0.0, 0.0, 1.0], [0.0, 0.0], 1.0, [0.0, 0.0], &plain, [0.0, 0.0], 2);
        let identity = &self.identity;
        self.draw(target, &canvas.view, [identity; 2 + MAX_NODES], &self.copy, &self.blends[0], whole, WHOLE);
        let row = size.0 * bytes_per_pixel;
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None, None, None, None, None, None]));
            self.context.CopyResource(staging, &target.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let rows = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * size.1);
            for (y, line) in out.chunks_exact_mut(row).enumerate() {
                line.copy_from_slice(&rows[y * pitch..y * pitch + row]);
            }
            self.context.Unmap(staging, 0);
        }
        Ok(())
    }

    fn paint(&mut self, layers: &[Layer], size: (usize, usize), background: Background) -> Result<(usize, usize)> {
        let size = (size.0.max(1), size.1.max(1));
        if self.canvas.as_ref().is_none_or(|canvas| canvas.size != size) {
            self.canvas = Some(self.surface(size, DXGI_FORMAT_R16G16B16A16_FLOAT, true)?);
            let soft = ((size.0 / 8).max(1), (size.1 / 8).max(1));
            self.soft = Some([self.surface(soft, DXGI_FORMAT_R16G16B16A16_FLOAT, true)?, self.surface(soft, DXGI_FORMAT_R16G16B16A16_FLOAT, true)?]);
        }
        for (i, layer) in layers.iter().enumerate() {
            let wanted = (layer.width.max(1), layer.height.max(1));
            let format = layer.pixels.format();
            if self.sources.get(i).is_none_or(|s| s.size != wanted || s.format != format) {
                let surface = self.surface(wanted, format, false)?;
                if i < self.sources.len() {
                    self.sources[i] = surface;
                } else {
                    self.sources.push(surface);
                }
            }
            let tables = layer.look.lut.into_iter().chain(layer.look.input).chain(layer.look.nodes.iter().flatten().map(|node| node.lut));
            for (path, lut) in tables {
                if !self.luts.contains_key(path) {
                    if self.luts.len() >= 48 {
                        self.luts.clear();
                    }
                    self.luts.insert(path.to_path_buf(), (lut.size, lut_view(&self.device, lut)?));
                }
            }
            let bytes_per_pixel = layer.pixels.bytes_per_pixel();
            let (data, len) = layer.pixels.data();
            if len >= wanted.0 * wanted.1 * bytes_per_pixel {
                unsafe { self.context.UpdateSubresource(&self.sources[i].texture, 0, None, data, (wanted.0 * bytes_per_pixel) as u32, 0) };
            }
        }
        unsafe {
            self.context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            self.context.VSSetShader(&self.vertex, None);
            self.context.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            self.context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            self.context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.context.RSSetState(&self.rasterizer);
        }
        let canvas = self.canvas.as_ref().ok_or_else(windows::core::Error::empty)?;
        let fill = if background == Background::White { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] };
        unsafe { self.context.ClearRenderTargetView(canvas.target.as_ref(), &fill) };
        let plain = Look::default();
        let whole = |step: [f32; 2]| constants([1.0, 0.0, 0.0, 1.0], [0.0, 0.0], 1.0, step, &plain, [0.0, 0.0], 2);
        let identity = &self.identity;
        if background == Background::Blur
            && let (Some(bottom), Some([a, b])) = (layers.first(), self.soft.as_ref())
        {
            unsafe { self.context.ClearRenderTargetView(a.target.as_ref(), &[0.0, 0.0, 0.0, 1.0]) };
            let (matrix, offset) = placement(bottom.width, bottom.height, a.size, &Transform::default(), true);
            let dipped = Look { dip: bottom.look.dip, ..Look::default() };
            self.draw(a, &self.sources[0].view, [identity; 2 + MAX_NODES], &self.layer, &self.blends[0], constants(matrix, offset, 1.0, [0.0, 0.0], &dipped, [0.0, 0.0], 2), WHOLE);
            for _ in 0..2 {
                self.draw(b, &a.view, [identity; 2 + MAX_NODES], &self.blur, &self.blends[0], whole([1.0 / a.size.0 as f32, 0.0]), WHOLE);
                self.draw(a, &b.view, [identity; 2 + MAX_NODES], &self.blur, &self.blends[0], whole([0.0, 1.0 / a.size.1 as f32]), WHOLE);
            }
            self.draw(canvas, &a.view, [identity; 2 + MAX_NODES], &self.layer, &self.blends[0], whole([0.0, 0.0]), WHOLE);
        }
        for (i, layer) in layers.iter().enumerate() {
            let (matrix, offset) = placement(layer.width, layer.height, size, &layer.transform, false);
            let blend = match layer.transform.blend {
                Blend::Normal => 0,
                Blend::Add => 1,
                Blend::Screen => 2,
                Blend::Multiply => 3,
            };
            let (lut_size, lut) = layer.look.lut.and_then(|(path, _)| self.luts.get(path)).map_or((2, identity), |(size, view)| (*size, view));
            let node_view = |k: usize| layer.look.nodes[k].and_then(|node| self.luts.get(node.lut.0)).map_or(identity, |(_, view)| view);
            let texel = [1.0 / layer.width.max(1) as f32, 1.0 / layer.height.max(1) as f32];
            let input = layer.look.input.and_then(|(path, _)| self.luts.get(path)).map_or(identity, |(_, view)| view);
            let mut drawn = constants(matrix, offset, layer.opacity.clamp(0.0, 1.0), [0.0, 0.0], &layer.look, texel, lut_size);
            drawn[CLIPPED_AT_WHITE] = if blend >= 2 { 1.0 } else { 0.0 };
            self.draw(canvas, &self.sources[i].view, [lut, node_view(0), node_view(1), node_view(2), input], &self.layer, &self.blends[blend], drawn, layer.crop);
        }
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, rgba: [u8; 4]) -> Vec<u8> {
        rgba.iter().copied().cycle().take(w * h * 4).collect()
    }

    fn at(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
        let i = (y * width + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3)
    }

    #[test]
    fn layers_are_placed_faded_and_blended() {
        let mut gpu = Compositor::software().unwrap();
        let red = solid(16, 9, [255, 0, 0, 255]);
        let blue = solid(10, 10, [0, 0, 255, 255]);
        let small = Transform { x: 0.25, y: 0.5, scale: 0.4, ..Transform::default() };
        let layers = [
            Layer { pixels: Pixels::Narrow(&red), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() },
            Layer { pixels: Pixels::Narrow(&blue), width: 10, height: 10, transform: small, opacity: 0.5, crop: WHOLE, look: Look::default() },
        ];
        let out = gpu.compose(&layers, (160, 90), Background::Black).unwrap();
        assert!(near(at(&out, 160, 150, 45), [255, 0, 0]), "the red picture fills a canvas of its shape");
        assert!(near(at(&out, 160, 40, 45), [128, 0, 128]), "half the blue over the red, a quarter of the way across");
        assert!(near(at(&out, 160, 90, 45), [255, 0, 0]), "the scaled-down blue does not reach the middle");

        let added = [Layer { pixels: Pixels::Narrow(&red), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() }, Layer { pixels: Pixels::Narrow(&blue), width: 10, height: 10, transform: Transform { blend: Blend::Add, scale: 4.0, ..Transform::default() }, opacity: 1.0, crop: WHOLE, look: Look::default() }];
        assert!(near(at(&gpu.compose(&added, (160, 90), Background::Black).unwrap(), 160, 80, 45), [255, 0, 255]));

        let half: Vec<u16> = [32768u16, 0, 0, 65535].repeat(16 * 9);
        let deep = [Layer { pixels: Pixels::Wide(&half), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() }];
        assert!(near(at(&gpu.compose(&deep, (160, 90), Background::Black).unwrap(), 160, 80, 45), [128, 0, 0]), "16-bit pixels are drawn too");

        let brighter = Look { grade: ColorGrade { exposure: 1.0, ..ColorGrade::default() }, ..Look::default() };
        let lit = [Layer { pixels: Pixels::Narrow(&red), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: brighter }];
        let wide = gpu.compose_wide(&lit, (160, 90), Background::Black).unwrap();
        assert!((wide[(45 * 160 + 80) * 4] - 2.0).abs() < 0.01, "red at twice the light stays twice white: {}", wide[(45 * 160 + 80) * 4]);
        assert_eq!(at(&gpu.compose(&lit, (160, 90), Background::Black).unwrap(), 160, 80, 45), [255, 0, 0], "and clips at white in 8 bits");
    }

    #[test]
    fn a_picture_of_another_shape_shows_the_background_beside_it() {
        let mut gpu = Compositor::software().unwrap();
        let green = solid(9, 16, [0, 200, 0, 255]);
        let layers = [Layer { pixels: Pixels::Narrow(&green), width: 9, height: 16, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() }];
        let black = gpu.compose(&layers, (160, 90), Background::Black).unwrap();
        assert!(near(at(&black, 160, 5, 45), [0, 0, 0]));
        assert!(near(at(&black, 160, 80, 45), [0, 200, 0]));
        let white = gpu.compose(&layers, (160, 90), Background::White).unwrap();
        assert!(near(at(&white, 160, 5, 45), [255, 255, 255]));
        let blurred = gpu.compose(&layers, (160, 90), Background::Blur).unwrap();
        assert!(at(&blurred, 160, 5, 45)[1] > 100, "the blurred picture fills the sides");
        let dipped = [Layer { pixels: Pixels::Narrow(&green), width: 9, height: 16, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look { dip: [0.0, 0.0, 0.0, 1.0], ..Look::default() } }];
        assert!(near(at(&gpu.compose(&dipped, (160, 90), Background::Blur).unwrap(), 160, 5, 45), [0, 0, 0]), "a dip takes the blurred fill with it");
    }

    #[test]
    fn a_cropped_layer_draws_only_inside_its_crop() {
        let mut gpu = Compositor::software().unwrap();
        let (red, blue) = (solid(16, 9, [255, 0, 0, 255]), solid(16, 9, [0, 0, 255, 255]));
        let layers = [
            Layer { pixels: Pixels::Narrow(&red), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() },
            Layer { pixels: Pixels::Narrow(&blue), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: [0.0, 0.0, 0.5, 1.0], look: Look::default() },
        ];
        let out = gpu.compose(&layers, (160, 90), Background::Black).unwrap();
        assert!(near(at(&out, 160, 40, 45), [0, 0, 255]));
        assert!(near(at(&out, 160, 120, 45), [255, 0, 0]));
    }

    #[test]
    fn a_layer_is_graded_and_looked_up_on_the_card() {
        let tint = solid(16, 9, [200, 100, 50, 255]);
        let with = |look: Look| {
            let layer = Layer { pixels: Pixels::Narrow(&tint), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look };
            at(&gpu_compose(&layer), 160, 80, 45)
        };
        fn gpu_compose(layer: &Layer) -> Vec<u8> {
            Compositor::software().unwrap().compose(std::slice::from_ref(layer), (160, 90), Background::Black).unwrap()
        }
        assert!(near(with(Look::default()), [200, 100, 50]), "a plain look changes nothing");
        let grey = with(Look { effects: Effects { grayscale: true, ..Effects::default() }, ..Look::default() });
        assert!(grey[0] == grey[1] && grey[1] == grey[2]);
        assert!(with(Look { grade: ColorGrade { brightness: 0.4, ..ColorGrade::default() }, ..Look::default() })[1] > 140);
        let invert = Lut { size: 2, rgb: Lut::identity().rgb.iter().map(|c| [1.0 - c[0], 1.0 - c[1], 1.0 - c[2]]).collect() };
        let inverted = with(Look { lut: Some((Path::new("invert.cube"), &invert)), lut_strength: 1.0, ..Look::default() });
        assert!(near(inverted, [55, 155, 205]), "{inverted:?}");
        let half = with(Look { lut: Some((Path::new("invert.cube"), &invert)), lut_strength: 0.5, ..Look::default() });
        assert!(near(half, [128, 128, 128]), "{half:?}");
    }

    #[test]
    fn denoising_smooths_grain_and_keeps_edges() {
        let mut grainy = Vec::new();
        for y in 0..18 {
            for x in 0..32 {
                let base: i32 = if x < 16 { 60 } else { 200 };
                let grain: i32 = if (x * 7 + y * 3) % 2 == 0 { 10 } else { -10 };
                let v = (base + grain) as u8;
                grainy.extend([v, v, v, 255]);
            }
        }
        let mut gpu = Compositor::software().unwrap();
        let mut look_at = |denoise: f32| {
            let layer = Layer { pixels: Pixels::Narrow(&grainy), width: 32, height: 18, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look { effects: Effects { denoise, ..Effects::default() }, ..Look::default() } };
            let pixels = gpu.compose(std::slice::from_ref(&layer), (32, 18), Background::Black).unwrap();
            let spread = (2..14).map(|x| at(&pixels, 32, x, 9)[0] as i32).fold((255, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
            (spread.1 - spread.0, at(&pixels, 32, 14, 9)[0], at(&pixels, 32, 17, 9)[0])
        };
        let (grain, _, _) = look_at(0.0);
        let (smoothed, dark, light) = look_at(1.0);
        assert!(grain >= 18 && smoothed <= 8, "grain {grain} becomes {smoothed}");
        assert!(dark < 80 && light > 180, "the edge stays sharp: {dark} {light}");
    }

    #[test]
    fn a_keyed_layer_lets_the_one_under_it_through() {
        let red = solid(16, 9, [220, 30, 30, 255]);
        let mut screen = solid(16, 9, [26, 191, 51, 255]);
        for y in 0..9 {
            screen[(y * 16 + 15) * 4..][..3].copy_from_slice(&[230, 200, 170]);
        }
        let mut gpu = Compositor::software().unwrap();
        let mut over = |look: Look| {
            let under = Layer { pixels: Pixels::Narrow(&red), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() };
            let top = Layer { pixels: Pixels::Narrow(&screen), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look };
            let pixels = gpu.compose(&[under, top], (160, 90), Background::Black).unwrap();
            (at(&pixels, 160, 80, 45), at(&pixels, 160, 157, 45))
        };
        let green = Keyer::default();
        let (keyed, skin) = over(Look { keyer: Some(green), ..Look::default() });
        assert!(near(keyed, [220, 30, 30]), "the green is gone: {keyed:?}");
        assert!(near(skin, [230, 200, 170]), "the rest stays: {skin:?}");
        assert!(green.matte([26.0 / 255.0, 191.0 / 255.0, 51.0 / 255.0]) < 0.01 && green.matte([0.9, 0.78, 0.67]) > 0.99);
        let (shown, _) = over(Look { keyer: Some(green), show_matte: true, ..Look::default() });
        assert!(near(shown, [0, 0, 0]), "the matte is black where keyed: {shown:?}");
        let ring = Window { width: 0.1, height: 0.1, soft: 0.0, invert: true, ..Window::default() };
        let (middle, edge) = over(Look { matte: Some(ring), ..Look::default() });
        assert!(near(middle, [220, 30, 30]) && near(edge, [230, 200, 170]), "an inverted matte cuts the middle out: {middle:?} {edge:?}");
        let dark = Keyer { kind: KeyKind::Luma, tolerance: 0.65, soft: 0.05, ..Keyer::default() };
        let (middle, edge) = over(Look { keyer: Some(dark), ..Look::default() });
        assert!(near(middle, [220, 30, 30]) && near(edge, [230, 200, 170]), "a luma key drops the dark: {middle:?} {edge:?}");
    }

    #[test]
    fn log_footage_is_turned_into_rec709_before_the_grade() {
        let grey = solid(16, 9, [105, 105, 105, 255]);
        let table = crate::fx::SourceColour::SLog3.table();
        let mut gpu = Compositor::software().unwrap();
        let mut with = |look: Look| {
            let layer = Layer { pixels: Pixels::Narrow(&grey), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look };
            at(&gpu.compose(std::slice::from_ref(&layer), (160, 90), Background::Black).unwrap(), 160, 80, 45)
        };
        let shown = with(Look { input: Some((Path::new("input:SLog3"), &table)), ..Look::default() });
        assert!(near(shown, [125, 125, 125]), "S-Log3 grey shows as Rec.709 grey: {shown:?}");
        let darker = with(Look { input: Some((Path::new("input:SLog3"), &table)), grade: ColorGrade { exposure: -1.0, ..ColorGrade::default() }, ..Look::default() });
        assert!(darker[0] < 100, "the grade comes after: {darker:?}");
    }

    #[test]
    fn a_node_changes_only_what_its_window_and_qualifier_take() {
        let invert = Lut { size: 2, rgb: Lut::identity().rgb.iter().map(|c| [1.0 - c[0], 1.0 - c[1], 1.0 - c[2]]).collect() };
        let mut halves = solid(16, 9, [200, 100, 50, 255]);
        for y in 0..9 {
            halves[(y * 16 + 15) * 4..][..3].copy_from_slice(&[50, 100, 200]);
        }
        let mut gpu = Compositor::software().unwrap();
        let mut with = |nodes: [Option<NodeLook>; MAX_NODES]| {
            let layer = Layer { pixels: Pixels::Narrow(&halves), width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look { nodes, ..Look::default() } };
            let pixels = gpu.compose(std::slice::from_ref(&layer), (160, 90), Background::Black).unwrap();
            (at(&pixels, 160, 80, 45), at(&pixels, 160, 5, 45), at(&pixels, 160, 157, 45))
        };
        let node = NodeLook { lut: (Path::new("invert"), &invert), qualifier: None, window: None, parallel: false, show_mask: false };
        let circle = Window { shape: WindowShape::Circle, width: 0.2, height: 0.2, soft: 0.0, ..Window::default() };
        let (middle, left, _) = with([Some(NodeLook { window: Some(circle), ..node }), None, None]);
        assert!(near(middle, [55, 155, 205]) && near(left, [200, 100, 50]), "inside the circle only: {middle:?} {left:?}");
        let (_, left, _) = with([Some(NodeLook { window: Some(Window { invert: true, ..circle }), ..node }), None, None]);
        assert!(near(left, [55, 155, 205]), "an inverted window takes the outside");

        let blues = Qualifier { hue: 0.611, hue_width: 0.08, soft: 0.02, ..Qualifier::default() };
        let (middle, _, right) = with([Some(NodeLook { qualifier: Some(blues), ..node }), None, None]);
        assert!(near(middle, [200, 100, 50]) && near(right, [205, 155, 55]), "only the blue is qualified: {middle:?} {right:?}");
        assert!(blues.amount([50.0 / 255.0, 100.0 / 255.0, 200.0 / 255.0]) > 0.99 && blues.amount([200.0 / 255.0, 100.0 / 255.0, 50.0 / 255.0]) < 0.01);

        let (middle, _, _) = with([Some(node), Some(NodeLook { parallel: true, ..node }), None]);
        assert!(near(middle, [55, 155, 205]), "two inverting nodes side by side average to one: {middle:?}");
        let (middle, _, _) = with([Some(node), Some(node), None]);
        assert!(near(middle, [200, 100, 50]), "one after the other they undo each other: {middle:?}");
        let (middle, left, _) = with([Some(NodeLook { window: Some(circle), show_mask: true, ..node }), None, None]);
        assert!(near(middle, [255, 255, 255]) && near(left, [0, 0, 0]), "the mask in grey");
    }

    #[test]
    fn a_turned_picture_is_turned_about_its_middle() {
        let (matrix, offset) = placement(16, 9, (160, 90), &Transform { rotation: 90.0, ..Transform::default() }, false);
        assert!(matrix[0].abs() < 1e-6 && (matrix[2] + 160.0 / 90.0).abs() < 1e-4);
        assert_eq!(offset, [0.0, 0.0]);
    }

    #[test]
    fn a_dipped_layer_goes_to_its_colour_after_its_grade() {
        let mut gpu = Compositor::software().unwrap();
        let (white, grey) = (solid(16, 9, [255, 255, 255, 255]), solid(16, 9, [100, 100, 100, 255]));
        let mut dipped = |pixels: &[u8], dip: [f32; 4], opacity: f32| {
            let layer = Layer { pixels: Pixels::Narrow(pixels), width: 16, height: 9, transform: Transform::default(), opacity, crop: WHOLE, look: Look { dip, ..Look::default() } };
            at(&gpu.compose(&[layer], (160, 90), Background::White).unwrap(), 160, 80, 45)
        };
        assert_eq!(dipped(&white, [0.0, 0.0, 0.0, 1.0], 1.0), [0, 0, 0], "white dipped all the way to black is black");
        assert!(near(dipped(&grey, [1.0, 1.0, 1.0, 0.5], 1.0), [178, 178, 178]), "halfway to white");
        assert!(near(dipped(&white, [0.0, 0.0, 0.0, 1.0], 0.5), [128, 128, 128]), "the black layer, half seen over the white background");
        assert!(near(dipped(&grey, [0.0; 4], 1.0), [100, 100, 100]), "no dip leaves it");
    }
}
