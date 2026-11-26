//! The files Windows cannot read, and ProRes and DNxHR exports, through FFmpeg's own
//! tools from its LGPL build, run as hidden child processes. Every function here says
//! nothing (returns `None` or an error) when those tools are not found.
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

const NO_WINDOW: u32 = 0x0800_0000;
const RATE: u32 = 48_000;

/// Where `ffmpeg.exe` and `ffprobe.exe` are: the folder `KALEIDO_FFMPEG` names, an
/// `ffmpeg` folder beside the running program (or its `bin`), or the build's own
/// `third_party\ffmpeg\bin`.
pub fn tools_dir() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::var_os("KALEIDO_FFMPEG").map(PathBuf::from).into_iter().collect();
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        places.push(dir.join("ffmpeg"));
        places.push(dir.join("ffmpeg").join("bin"));
    }
    places.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third_party").join("ffmpeg").join("bin"));
    places.into_iter().find(|dir| dir.join("ffmpeg.exe").is_file() && dir.join("ffprobe.exe").is_file())
}

pub fn available() -> bool {
    tools_dir().is_some()
}

fn tool(name: &str) -> Option<Command> {
    let mut command = Command::new(tools_dir()?.join(name));
    command.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    Some(command)
}

/// What `ffprobe` tells of a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    pub duration: f32,
    pub size: (u32, u32),
    pub fps: f32,
    pub audio_tracks: u32,
    pub has_video: bool,
}

fn rate(text: &str) -> f32 {
    match text.split_once('/') {
        Some((n, d)) => n.parse::<f32>().unwrap_or(0.0) / d.parse::<f32>().unwrap_or(1.0).max(1e-6),
        None => text.parse().unwrap_or(0.0),
    }
}

/// Reads `ffprobe`'s JSON for a file: its length, its first picture stream's size and
/// rate, and how many sound streams it has.
pub fn parse_probe(json: &str) -> Option<Probe> {
    let all: serde_json::Value = serde_json::from_str(json).ok()?;
    let streams = all.get("streams")?.as_array()?;
    let kind = |s: &serde_json::Value| s.get("codec_type").and_then(|t| t.as_str()).unwrap_or("").to_owned();
    let picture = streams.iter().find(|s| kind(s) == "video" && s.get("disposition").and_then(|d| d.get("attached_pic")).and_then(|a| a.as_i64()) != Some(1));
    let audio_tracks = streams.iter().filter(|s| kind(s) == "audio").count() as u32;
    let text = |v: Option<&serde_json::Value>, key: &str| v.and_then(|v| v.get(key)).and_then(|t| t.as_str()).map(str::to_owned);
    let duration = text(all.get("format"), "duration").and_then(|d| d.parse().ok()).unwrap_or(0.0);
    let number = |key: &str| picture.and_then(|p| p.get(key)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let fps = text(picture, "avg_frame_rate").map(|r| rate(&r)).filter(|r| *r > 0.0).or_else(|| text(picture, "r_frame_rate").map(|r| rate(&r))).unwrap_or(0.0);
    (picture.is_some() || audio_tracks > 0).then_some(Probe { duration, size: (number("width"), number("height")), fps, audio_tracks, has_video: picture.is_some() })
}

pub fn probe(file: &Path) -> Option<Probe> {
    let out = tool("ffprobe.exe")?.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(file).output().ok()?;
    parse_probe(&String::from_utf8_lossy(&out.stdout))
}

/// Sound stream `stream` of `file`, as 48 kHz stereo.
pub fn decode_audio(file: &Path, stream: usize) -> Option<Vec<[f32; 2]>> {
    let out = tool("ffmpeg.exe")?.args(["-v", "error", "-i"]).arg(file).args(["-map", &format!("0:a:{stream}"), "-vn", "-f", "f32le", "-ac", "2", "-ar", &RATE.to_string(), "-"]).output().ok()?;
    let samples: Vec<[f32; 2]> = out.stdout.chunks_exact(8).map(|c| [f32::from_le_bytes([c[0], c[1], c[2], c[3]]), f32::from_le_bytes([c[4], c[5], c[6], c[7]])]).collect();
    (!samples.is_empty()).then_some(samples)
}

/// The size a `size` picture is drawn at to fit within `most`, even on both sides.
fn fitted(size: (u32, u32), most: (u32, u32)) -> (usize, usize) {
    let scale = (f64::from(most.0) / f64::from(size.0.max(1))).min(f64::from(most.1) / f64::from(size.1.max(1))).min(1.0);
    let even = |v: f64| ((v.round() as usize) & !1).max(2);
    (even(f64::from(size.0) * scale), even(f64::from(size.1) * scale))
}

/// Reads a file's pictures through `ffmpeg`, keeping one process going while the
/// pictures asked for follow one another, and starting another after a jump.
pub struct Reader {
    file: PathBuf,
    size: (usize, usize),
    fps: f32,
    wide: bool,
    running: Option<(Child, ChildStdout, f32)>,
}

impl Reader {
    /// A reader of `file` drawing its pictures within `most`, when it has pictures.
    pub fn open(file: &Path, most: (u32, u32)) -> Option<Reader> {
        let probe = probe(file).filter(|p| p.has_video && p.size.0 > 0)?;
        Some(Reader { file: file.to_path_buf(), size: fitted(probe.size, most), fps: if probe.fps > 0.0 { probe.fps } else { 30.0 }, wide: false, running: None })
    }

    /// A reader of `file` that gives 16 bits a channel, for files with more than 8.
    pub fn open_wide(file: &Path, most: (u32, u32)) -> Option<Reader> {
        let mut reader = Reader::open(file, most)?;
        reader.wide = true;
        Some(reader)
    }

    fn start(&mut self, at: f32) -> Option<()> {
        self.stop();
        let (w, h) = self.size;
        let mut child = tool("ffmpeg.exe")?
            .args(["-v", "error", "-ss", &format!("{:.4}", at.max(0.0)), "-i"])
            .arg(&self.file)
            .args(["-an", "-vf", &format!("scale={w}:{h}"), "-pix_fmt", if self.wide { "rgba64le" } else { "rgba" }, "-f", "rawvideo", "-"])
            .spawn()
            .ok()?;
        let out = child.stdout.take()?;
        self.running = Some((child, out, at.max(0.0)));
        Some(())
    }

    fn stop(&mut self) {
        if let Some((mut child, _, _)) = self.running.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// The picture at `at`, read on from the one before when it follows it.
    pub fn frame(&mut self, at: Duration) -> Option<(usize, usize, Vec<u8>)> {
        let picture = self.read(at)?;
        let (w, h) = self.size;
        Some((w, h, if self.wide { picture.chunks_exact(2).map(|c| c[1]).collect() } else { picture }))
    }

    /// `frame` at 16 bits a channel, from a reader opened with `open_wide`.
    pub fn frame_wide(&mut self, at: Duration) -> Option<(usize, usize, Vec<u16>)> {
        let picture = self.read(at)?;
        let (w, h) = self.size;
        Some((w, h, if self.wide { picture.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect() } else { picture.iter().map(|v| u16::from(*v) * 257).collect() }))
    }

    fn read(&mut self, at: Duration) -> Option<Vec<u8>> {
        let at = at.as_secs_f32();
        let step = 1.0 / self.fps;
        let follows = self.running.as_ref().is_some_and(|(_, _, next)| at >= *next - 1.5 * step && at <= *next + 2.0);
        if !follows {
            self.start(at)?;
        }
        let (w, h) = self.size;
        let mut picture = vec![0u8; w * h * if self.wide { 8 } else { 4 }];
        loop {
            let (_, out, next) = self.running.as_mut()?;
            if out.read_exact(&mut picture).is_err() {
                self.stop();
                return None;
            }
            let shown = *next;
            *next += step;
            if shown + 0.5 * step >= at {
                return Some(picture);
            }
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A small picture of `file` a second in (or at its start), within `most`.
pub fn thumbnail(file: &Path, most: (u32, u32)) -> Option<(usize, usize, Vec<u8>)> {
    let mut reader = Reader::open(file, most)?;
    reader.frame(Duration::from_secs(1)).or_else(|| reader.frame(Duration::ZERO))
}

/// What an FFmpeg export is written as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Intermediate {
    /// Apple ProRes 422 HQ, 10-bit, in a QuickTime file.
    ProRes,
    /// Avid DNxHR HQ, in a QuickTime file.
    Dnxhr,
    /// ProRes 422 HQ, 10-bit, as Rec.2100 HDR: Rec.2020 colours, PQ or HLG.
    ProResHdr(Hdr),
}

/// How an HDR file carries light.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hdr {
    Pq,
    Hlg,
}

const REC709_TO_REC2020: [[f32; 3]; 3] = [[0.627_404, 0.329_283, 0.043_313], [0.069_097, 0.919_540, 0.011_362], [0.016_391, 0.088_013, 0.895_595]];

/// The code value `hdr` gives light `light` (1 for diffuse white, 203 nits).
fn encode_hdr(hdr: Hdr, light: f32) -> f32 {
    let light = light.max(0.0);
    match hdr {
        Hdr::Pq => {
            let (m1, m2, c1, c2, c3) = (0.159_301_76f32, 78.843_75f32, 0.835_937_5f32, 18.851_563f32, 18.6875f32);
            let y = (light * 203.0 / 10_000.0).powf(m1);
            ((c1 + c2 * y) / (1.0 + c3 * y)).powf(m2)
        }
        Hdr::Hlg => {
            let (a, b, c) = (0.178_832_77f32, 0.284_668_92f32, 0.559_910_7f32);
            let scene = (light * 203.0 / 1000.0).powf(1.0 / 1.2);
            if scene <= 1.0 / 12.0 { (3.0 * scene).sqrt() } else { a * (12.0 * scene - b).ln() + c }
        }
    }
}

/// The most light PQ carries, 10,000 nits, as a multiple of diffuse white.
const PEAK: f32 = 10_000.0 / 203.0;

/// An 8-bit Rec.709 RGBA picture as 16-bit Rec.2020 RGB carrying it as HDR: its
/// colours taken to the wider gamut and its white put at 203 nits.
pub fn to_hdr(rgba: &[u8], hdr: Hdr) -> Vec<u8> {
    to_hdr_wide(&rgba.iter().map(|v| f32::from(*v) / 255.0).collect::<Vec<_>>(), hdr)
}

/// A Rec.709 RGBA picture in floating point, 1 for diffuse white, as 16-bit Rec.2020
/// RGB carrying it as HDR: white at 203 nits and what is brighter above it, up to
/// what the carrier holds.
pub fn to_hdr_wide(rgba: &[f32], hdr: Hdr) -> Vec<u8> {
    let steps = 4096;
    let linear: Vec<f32> = (0..=steps).map(|i| (i as f32 / steps as f32).powf(2.4)).collect();
    let to_light = |v: f32| {
        if v > 1.0 {
            return v.powf(2.4).min(PEAK);
        }
        let at = v.max(0.0) * steps as f32;
        let i = (at as usize).min(steps - 1);
        linear[i] + (linear[i + 1] - linear[i]) * (at - i as f32)
    };
    let below: Vec<f32> = (0..=steps).map(|i| encode_hdr(hdr, i as f32 / steps as f32)).collect();
    let above: Vec<f32> = (0..=steps).map(|i| encode_hdr(hdr, 1.0 + (PEAK - 1.0) * i as f32 / steps as f32)).collect();
    let encode = |light: f32| {
        let (table, at) = if light <= 1.0 { (&below, light.max(0.0) * steps as f32) } else { (&above, (light.min(PEAK) - 1.0) / (PEAK - 1.0) * steps as f32) };
        let i = (at as usize).min(steps - 1);
        table[i] + (table[i + 1] - table[i]) * (at - i as f32)
    };
    let mut out = Vec::with_capacity(rgba.len() / 4 * 6);
    for p in rgba.chunks_exact(4) {
        let c = [to_light(p[0]), to_light(p[1]), to_light(p[2])];
        for row in REC709_TO_REC2020 {
            let v = (encode(row[0] * c[0] + row[1] * c[1] + row[2] * c[2]) * 65535.0).round().clamp(0.0, 65535.0) as u16;
            out.extend(v.to_le_bytes());
        }
    }
    out
}

/// Writes pictures and the sound under them into a file through `ffmpeg`.
pub struct Writer {
    child: Child,
    input: Option<ChildStdin>,
    sound: PathBuf,
    hdr: Option<Hdr>,
}

impl Writer {
    /// Starts writing `output` as `kind`, `size` at `fps`, with `sound` (48 kHz stereo)
    /// under it.
    pub fn create(output: &Path, kind: Intermediate, size: (u32, u32), fps: u32, sound: &[[f32; 2]]) -> Result<Writer, String> {
        let mut command = tool("ffmpeg.exe").ok_or("FFmpeg was not found beside Kaleido Suite")?;
        let sound_file = std::env::temp_dir().join(format!("kaleido-suite-sound-{}-{}.f32", std::process::id(), output.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())));
        let bytes: Vec<u8> = sound.iter().flat_map(|s| s[0].to_le_bytes().into_iter().chain(s[1].to_le_bytes())).collect();
        std::fs::write(&sound_file, bytes).map_err(|e| format!("Could not stage the sound: {e}"))?;
        let hdr = match kind {
            Intermediate::ProResHdr(hdr) => Some(hdr),
            _ => None,
        };
        let codec: [&str; 6] = match kind {
            Intermediate::Dnxhr => ["-c:v", "dnxhd", "-profile:v", "dnxhr_hq", "-pix_fmt", "yuv422p"],
            _ => ["-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"],
        };
        let colour: [&str; 2] = match hdr {
            None => ["-vf", "scale=out_color_matrix=bt709:out_range=tv,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv"],
            Some(Hdr::Pq) => ["-vf", "scale=out_color_matrix=bt2020:out_range=tv,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc:range=tv"],
            Some(Hdr::Hlg) => ["-vf", "scale=out_color_matrix=bt2020:out_range=tv,setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc:range=tv"],
        };
        let input = if hdr.is_some() { "rgb48le" } else { "rgba" };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .args(["-v", "error", "-f", "rawvideo", "-pix_fmt", input, "-s", &format!("{}x{}", size.0, size.1), "-r", &fps.to_string(), "-i", "-"])
            .args(["-f", "f32le", "-ar", &RATE.to_string(), "-ac", "2", "-i"])
            .arg(&sound_file)
            .args(codec)
            .args(colour)
            .args(["-c:a", "pcm_s24le", "-shortest", "-n"])
            .arg(output);
        let mut child = command.spawn().map_err(|e| format!("FFmpeg would not start: {e}"))?;
        let input = child.stdin.take();
        Ok(Writer { child, input, sound: sound_file, hdr })
    }

    pub fn push(&mut self, rgba: &[u8]) -> Result<(), String> {
        let pixels = self.hdr.map(|hdr| to_hdr(rgba, hdr));
        let bytes = pixels.as_deref().unwrap_or(rgba);
        self.input.as_mut().ok_or("FFmpeg stopped")?.write_all(bytes).map_err(|_| "FFmpeg stopped taking pictures".to_owned())
    }

    /// `push` for a picture in floating point, whose highlights an HDR file keeps.
    pub fn push_wide(&mut self, rgba: &[f32]) -> Result<(), String> {
        match self.hdr {
            Some(hdr) => {
                let bytes = to_hdr_wide(rgba, hdr);
                self.input.as_mut().ok_or("FFmpeg stopped")?.write_all(&bytes).map_err(|_| "FFmpeg stopped taking pictures".to_owned())
            }
            None => self.push(&rgba.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect::<Vec<_>>()),
        }
    }

    /// Ends the file, and says whether FFmpeg wrote it.
    pub fn finish(mut self) -> Result<(), String> {
        drop(self.input.take());
        let done = self.child.wait().map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&self.sound);
        if done.success() { Ok(()) } else { Err("FFmpeg could not write the file".to_owned()) }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if self.input.take().is_some() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_file(&self.sound);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_lands_at_203_nits_in_both_hdr_carriers() {
        let white = to_hdr(&[255, 255, 255, 255], Hdr::Pq);
        let code = u16::from_le_bytes([white[0], white[1]]) as f32 / 65535.0;
        assert!((code - 0.5807).abs() < 0.002, "PQ code of 203 nits: {code}");
        let hlg = to_hdr(&[255, 255, 255, 255], Hdr::Hlg);
        let code = u16::from_le_bytes([hlg[0], hlg[1]]) as f32 / 65535.0;
        assert!((code - 0.75).abs() < 0.01, "HLG code of 203 nits: {code}");
        let red = to_hdr(&[255, 0, 0, 255], Hdr::Pq);
        let channels: Vec<u16> = red.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert!(channels[0] > channels[1] && channels[1] > channels[2] && channels[2] > 0, "Rec.709 red sits inside Rec.2020: {channels:?}");

        let thousand_nits = (1000.0f32 / 203.0).powf(1.0 / 2.4);
        let bright = to_hdr_wide(&[thousand_nits, thousand_nits, thousand_nits, 1.0], Hdr::Pq);
        let code = u16::from_le_bytes([bright[0], bright[1]]) as f32 / 65535.0;
        assert!((code - 0.7518).abs() < 0.003, "a highlight past white keeps its 1,000 nits: {code}");
        let past = to_hdr_wide(&[9.0, 9.0, 9.0, 1.0], Hdr::Pq);
        assert_eq!(u16::from_le_bytes([past[0], past[1]]), 65535, "PQ stops at 10,000 nits");
    }

    #[test]
    fn ffprobe_s_words_are_read_into_a_file_s_shape() {
        let json = r#"{"streams":[{"codec_type":"video","width":3840,"height":2160,"avg_frame_rate":"24000/1001","disposition":{"attached_pic":0}},{"codec_type":"audio"},{"codec_type":"audio"}],"format":{"duration":"12.5"}}"#;
        let p = parse_probe(json).unwrap();
        assert_eq!((p.size, p.audio_tracks, p.has_video, p.duration), ((3840, 2160), 2, true, 12.5));
        assert!((p.fps - 23.976).abs() < 1e-3);
        let sound = parse_probe(r#"{"streams":[{"codec_type":"audio"}],"format":{"duration":"3"}}"#).unwrap();
        assert!(!sound.has_video && sound.audio_tracks == 1);
        assert_eq!(parse_probe(r#"{"streams":[]}"#), None);
        assert_eq!(fitted((3840, 2160), (800, 800)), (800, 450));
        assert_eq!(fitted((101, 51), (4000, 4000)), (100, 50));
    }

    #[test]
    fn a_file_windows_cannot_read_goes_through_ffmpeg_and_back() {
        if !available() {
            return;
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ffmpeg-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("bars.mov");
        let sound: Vec<[f32; 2]> = (0..RATE as usize).map(|i| [((i as f32) * 0.05).sin() * 0.5; 2]).collect();
        let mut writer = Writer::create(&out, Intermediate::ProRes, (64, 36), 25, &sound).unwrap();
        for i in 0..25u8 {
            let colour = [i * 10, 128, 255 - i * 10, 255];
            writer.push(&colour.repeat(64 * 36)).unwrap();
        }
        writer.finish().unwrap();
        let p = probe(&out).unwrap();
        assert_eq!((p.size, p.audio_tracks), ((64, 36), 1));
        assert!((p.duration - 1.0).abs() < 0.1, "{p:?}");
        let mut reader = Reader::open(&out, (64, 36)).unwrap();
        let (w, h, first) = reader.frame(Duration::ZERO).unwrap();
        assert_eq!((w, h), (64, 36));
        assert!(first[2] > 230 && first[0] < 20, "the first frame's colour: {:?}", &first[..4]);
        let (_, _, later) = reader.frame(Duration::from_millis(800)).unwrap();
        assert!(later[0] > 180, "read on to the frame at 0.8 s: {:?}", &later[..4]);
        let heard = decode_audio(&out, 0).unwrap();
        assert!((heard.len() as i64 - RATE as i64).abs() < 2000 && heard.iter().any(|s| s[0].abs() > 0.4));
        let hdr = dir.join("hdr.mov");
        let mut writer = Writer::create(&hdr, Intermediate::ProResHdr(Hdr::Pq), (64, 36), 25, &sound[..4800]).unwrap();
        writer.push(&[255u8, 255, 255, 255].repeat(64 * 36)).unwrap();
        writer.finish().unwrap();
        let json = String::from_utf8_lossy(&tool("ffprobe.exe").unwrap().args(["-v", "error", "-print_format", "json", "-show_streams"]).arg(&hdr).output().unwrap().stdout).into_owned();
        assert!(json.contains("smpte2084") && json.contains("bt2020"), "tagged as PQ in Rec.2020: {json}");
        let dnx = dir.join("dnx.mov");
        let mut writer = Writer::create(&dnx, Intermediate::Dnxhr, (1280, 720), 25, &sound[..4800]).unwrap();
        writer.push(&[50u8, 60, 70, 255].repeat(1280 * 720)).unwrap();
        writer.finish().unwrap();
        assert!(probe(&dnx).is_some_and(|p| p.size == (1280, 720)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
