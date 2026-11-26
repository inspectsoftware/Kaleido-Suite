//! The compositor: a timeline's layers drawn on the GPU through Direct3D 11, each placed,
//! scaled, turned, faded and blended onto a canvas, over a black, white or blurred
//! background, and read back as RGBA. The preview and the export both draw with it.
use crate::fx::{Background, Blend, ColorGrade, Effects, Lut, Transform};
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
            Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC},
        },
    },
    core::{Result, s},
};

const SHADERS: &str = r"
cbuffer Layer : register(b0) { float4 m; float4 o; float4 p; float4 g0; float4 g1; float4 g2; float4 g3; };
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
SamplerState linear_clamp : register(s0);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
float4 sharpened(float2 uv) {
    float4 c = picture.Sample(linear_clamp, uv);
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
    c = (c * g0.x - 0.5) * g0.y + 0.5 + g0.z;
    c.r *= g1.x;
    c.b *= g1.y;
    c = dot(c, LUMA) + (c - dot(c, LUMA)) * g0.w;
    if (g1.z > 0.5) { c = dot(c, LUMA); }
    if (g1.w > 0.5) { c = min(float3(dot(c, float3(0.393, 0.769, 0.189)), dot(c, float3(0.349, 0.686, 0.168)), dot(c, float3(0.272, 0.534, 0.131))), 1.0); }
    c = saturate(c);
    if (g2.w > 0.0) { c = lerp(c, look_up.SampleLevel(linear_clamp, c * g3.z + g3.w, 0).rgb, g2.w); }
    if (g2.x > 0.0) {
        float2 d = uv * 2.0 - 1.0;
        c *= saturate(1.0 - dot(d, d) * 0.5 * g2.x * 1.15);
    }
    return saturate(c);
}
float4 layer(Vertex v) : SV_Target {
    float4 c = sharpened(v.uv);
    float a = c.a * o.z;
    return float4(graded(c.rgb, v.uv) * a, a);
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

/// One picture to draw: its pixels, where it goes, and how much of it shows.
pub struct Layer<'a> {
    pub rgba: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub transform: Transform,
    /// The transform's opacity times anything else that fades the layer.
    pub opacity: f32,
    /// The part of the canvas it may draw on: left, top, right, bottom, from 0 to 1.
    pub crop: [f32; 4],
    pub look: Look<'a>,
}

/// How a layer's own pixels are changed before it is placed: colour, effects, and a
/// look-up table mixed in at `lut_strength`.
#[derive(Clone, Copy, Default)]
pub struct Look<'a> {
    pub grade: ColorGrade,
    pub effects: Effects,
    pub lut: Option<(&'a Path, &'a Lut)>,
    pub lut_strength: f32,
}

fn constants(matrix: [f32; 4], offset: [f32; 2], opacity: f32, step: [f32; 2], look: &Look, texel: [f32; 2], lut_size: usize) -> [f32; 28] {
    let (g, fx) = (&look.grade, &look.effects);
    let n = lut_size.max(2) as f32;
    let blur = if fx.blur >= 0.5 { fx.blur.round().clamp(1.0, 12.0) } else { 0.0 };
    #[rustfmt::skip]
    let all = [
        matrix[0], matrix[1], matrix[2], matrix[3],
        offset[0], offset[1], opacity, 0.0,
        step[0], step[1], 0.0, 0.0,
        2f32.powf(g.exposure), 1.0 + g.contrast, g.brightness * 0.5, (1.0 + g.saturation).max(0.0),
        1.0 + g.temperature * 0.18, 1.0 - g.temperature * 0.18, fx.grayscale as u8 as f32, fx.sepia as u8 as f32,
        fx.vignette, blur, fx.sharpen, if look.lut.is_some() { look.lut_strength } else { 0.0 },
        texel[0], texel[1], (n - 1.0) / n, 0.5 / n,
    ];
    all
}

struct Surface {
    size: (usize, usize),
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
    sampler: ID3D11SamplerState,
    rasterizer: ID3D11RasterizerState,
    blends: [ID3D11BlendState; 4],
    constants: ID3D11Buffer,
    identity: ID3D11ShaderResourceView,
    luts: HashMap<PathBuf, (usize, ID3D11ShaderResourceView)>,
    sources: Vec<Surface>,
    canvas: Option<(Surface, ID3D11Texture2D)>,
    soft: Option<[Surface; 2]>,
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
        let (mut vertex, mut layer, mut blur, mut sampler, mut rasterizer, mut constants) = (None, None, None, None, None, None);
        unsafe {
            device.CreateVertexShader(&compile("vs", "vs_4_0")?, None, Some(&mut vertex))?;
            device.CreatePixelShader(&compile("layer", "ps_4_0")?, None, Some(&mut layer))?;
            device.CreatePixelShader(&compile("blur", "ps_4_0")?, None, Some(&mut blur))?;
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
            let buffer = D3D11_BUFFER_DESC { ByteWidth: 112, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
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
            sampler: sampler.ok_or_else(missing)?,
            rasterizer: rasterizer.ok_or_else(missing)?,
            blends,
            constants: constants.ok_or_else(missing)?,
            identity,
            luts: HashMap::new(),
            sources: Vec::new(),
            canvas: None,
            soft: None,
        })
    }

    fn surface(&self, size: (usize, usize), target: bool) -> Result<Surface> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1) as u32,
            Height: size.1.max(1) as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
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
        Ok(Surface { size, texture: texture.ok_or_else(windows::core::Error::empty)?, view: view.ok_or_else(windows::core::Error::empty)?, target: rtv })
    }

    fn readback(&self, size: (usize, usize)) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1) as u32,
            Height: size.1.max(1) as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        texture.ok_or_else(windows::core::Error::empty)
    }

    fn draw(&self, target: &Surface, source: &ID3D11ShaderResourceView, lut: &ID3D11ShaderResourceView, shader: &ID3D11PixelShader, blend: &ID3D11BlendState, constants: [f32; 28], crop: [f32; 4]) {
        let (w, h) = (target.size.0 as f32, target.size.1 as f32);
        let scissor = windows::Win32::Foundation::RECT { left: (crop[0] * w).round() as i32, top: (crop[1] * h).round() as i32, right: (crop[2] * w).round() as i32, bottom: (crop[3] * h).round() as i32 };
        unsafe {
            let context = &self.context;
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(Some(&[target.target.clone()]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w, Height: h, MaxDepth: 1.0, ..Default::default() }]));
            context.RSSetScissorRects(Some(&[scissor]));
            context.UpdateSubresource(&self.constants, 0, None, constants.as_ptr().cast(), 0, 0);
            context.PSSetShader(shader, None);
            context.OMSetBlendState(blend, None, u32::MAX);
            context.PSSetShaderResources(0, Some(&[Some(source.clone()), Some(lut.clone())]));
            context.Draw(4, 0);
        }
    }

    /// Draws `layers`, the first at the bottom, onto a `size` canvas over `background`,
    /// and returns its pixels as opaque RGBA. A blurred background is the bottom layer
    /// stretched to cover the canvas and blurred.
    pub fn compose(&mut self, layers: &[Layer], size: (usize, usize), background: Background) -> Result<Vec<u8>> {
        let size = (size.0.max(1), size.1.max(1));
        if self.canvas.as_ref().is_none_or(|(canvas, _)| canvas.size != size) {
            self.canvas = Some((self.surface(size, true)?, self.readback(size)?));
            let soft = ((size.0 / 8).max(1), (size.1 / 8).max(1));
            self.soft = Some([self.surface(soft, true)?, self.surface(soft, true)?]);
        }
        for (i, layer) in layers.iter().enumerate() {
            let wanted = (layer.width.max(1), layer.height.max(1));
            if self.sources.get(i).is_none_or(|s| s.size != wanted) {
                let surface = self.surface(wanted, false)?;
                if i < self.sources.len() {
                    self.sources[i] = surface;
                } else {
                    self.sources.push(surface);
                }
            }
            if let Some((path, lut)) = layer.look.lut
                && !self.luts.contains_key(path)
            {
                if self.luts.len() >= 32 {
                    self.luts.clear();
                }
                self.luts.insert(path.to_path_buf(), (lut.size, lut_view(&self.device, lut)?));
            }
            if layer.rgba.len() >= wanted.0 * wanted.1 * 4 {
                unsafe { self.context.UpdateSubresource(&self.sources[i].texture, 0, None, layer.rgba.as_ptr().cast(), (wanted.0 * 4) as u32, 0) };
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
        let (canvas, staging) = self.canvas.as_ref().ok_or_else(windows::core::Error::empty)?;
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
            self.draw(a, &self.sources[0].view, identity, &self.layer, &self.blends[0], constants(matrix, offset, 1.0, [0.0, 0.0], &plain, [0.0, 0.0], 2), WHOLE);
            for _ in 0..2 {
                self.draw(b, &a.view, identity, &self.blur, &self.blends[0], whole([1.0 / a.size.0 as f32, 0.0]), WHOLE);
                self.draw(a, &b.view, identity, &self.blur, &self.blends[0], whole([0.0, 1.0 / a.size.1 as f32]), WHOLE);
            }
            self.draw(canvas, &a.view, identity, &self.layer, &self.blends[0], whole([0.0, 0.0]), WHOLE);
        }
        for (i, layer) in layers.iter().enumerate() {
            let (matrix, offset) = placement(layer.width, layer.height, size, &layer.transform, false);
            let blend = &self.blends[match layer.transform.blend {
                Blend::Normal => 0,
                Blend::Add => 1,
                Blend::Screen => 2,
                Blend::Multiply => 3,
            }];
            let (lut_size, lut) = layer.look.lut.and_then(|(path, _)| self.luts.get(path)).map_or((2, identity), |(size, view)| (*size, view));
            let texel = [1.0 / layer.width.max(1) as f32, 1.0 / layer.height.max(1) as f32];
            self.draw(canvas, &self.sources[i].view, lut, &self.layer, blend, constants(matrix, offset, layer.opacity.clamp(0.0, 1.0), [0.0, 0.0], &layer.look, texel, lut_size), layer.crop);
        }
        let mut out = vec![0u8; size.0 * size.1 * 4];
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None, None]));
            self.context.CopyResource(staging, &canvas.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let rows = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * size.1);
            for (y, row) in out.chunks_exact_mut(size.0 * 4).enumerate() {
                row.copy_from_slice(&rows[y * pitch..y * pitch + size.0 * 4]);
            }
            self.context.Unmap(staging, 0);
        }
        for pixel in out.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(out)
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
            Layer { rgba: &red, width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() },
            Layer { rgba: &blue, width: 10, height: 10, transform: small, opacity: 0.5, crop: WHOLE, look: Look::default() },
        ];
        let out = gpu.compose(&layers, (160, 90), Background::Black).unwrap();
        assert!(near(at(&out, 160, 150, 45), [255, 0, 0]), "the red picture fills a canvas of its shape");
        assert!(near(at(&out, 160, 40, 45), [128, 0, 128]), "half the blue over the red, a quarter of the way across");
        assert!(near(at(&out, 160, 90, 45), [255, 0, 0]), "the scaled-down blue does not reach the middle");

        let added = [Layer { rgba: &red, width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() }, Layer { rgba: &blue, width: 10, height: 10, transform: Transform { blend: Blend::Add, scale: 4.0, ..Transform::default() }, opacity: 1.0, crop: WHOLE, look: Look::default() }];
        assert!(near(at(&gpu.compose(&added, (160, 90), Background::Black).unwrap(), 160, 80, 45), [255, 0, 255]));
    }

    #[test]
    fn a_picture_of_another_shape_shows_the_background_beside_it() {
        let mut gpu = Compositor::software().unwrap();
        let green = solid(9, 16, [0, 200, 0, 255]);
        let layers = [Layer { rgba: &green, width: 9, height: 16, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() }];
        let black = gpu.compose(&layers, (160, 90), Background::Black).unwrap();
        assert!(near(at(&black, 160, 5, 45), [0, 0, 0]));
        assert!(near(at(&black, 160, 80, 45), [0, 200, 0]));
        let white = gpu.compose(&layers, (160, 90), Background::White).unwrap();
        assert!(near(at(&white, 160, 5, 45), [255, 255, 255]));
        let blurred = gpu.compose(&layers, (160, 90), Background::Blur).unwrap();
        assert!(at(&blurred, 160, 5, 45)[1] > 100, "the blurred picture fills the sides");
    }

    #[test]
    fn a_cropped_layer_draws_only_inside_its_crop() {
        let mut gpu = Compositor::software().unwrap();
        let (red, blue) = (solid(16, 9, [255, 0, 0, 255]), solid(16, 9, [0, 0, 255, 255]));
        let layers = [
            Layer { rgba: &red, width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look: Look::default() },
            Layer { rgba: &blue, width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: [0.0, 0.0, 0.5, 1.0], look: Look::default() },
        ];
        let out = gpu.compose(&layers, (160, 90), Background::Black).unwrap();
        assert!(near(at(&out, 160, 40, 45), [0, 0, 255]));
        assert!(near(at(&out, 160, 120, 45), [255, 0, 0]));
    }

    #[test]
    fn a_layer_is_graded_and_looked_up_on_the_card() {
        let tint = solid(16, 9, [200, 100, 50, 255]);
        let with = |look: Look| {
            let layer = Layer { rgba: &tint, width: 16, height: 9, transform: Transform::default(), opacity: 1.0, crop: WHOLE, look };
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
    fn a_turned_picture_is_turned_about_its_middle() {
        let (matrix, offset) = placement(16, 9, (160, 90), &Transform { rotation: 90.0, ..Transform::default() }, false);
        assert!(matrix[0].abs() < 1e-6 && (matrix[2] + 160.0 / 90.0).abs() < 1e-4);
        assert_eq!(offset, [0.0, 0.0]);
    }
}
