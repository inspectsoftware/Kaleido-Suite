//! Captions from speech, through whisper.cpp's own command-line tool (MIT licence) run
//! as a hidden child process on a speech model downloaded on first use.
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const NO_WINDOW: u32 = 0x0800_0000;

/// The speech model the app uses, and where whisper.cpp publishes it.
pub const MODEL: (&str, &str) = ("ggml-base.bin", "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin");

/// Where `whisper-cli.exe` is: the folder `KALEIDO_WHISPER` names, a `whisper` folder
/// beside the running program, or the build's own `third_party\whisper\Release`.
pub fn tools_dir() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::var_os("KALEIDO_WHISPER").map(PathBuf::from).into_iter().collect();
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        places.push(dir.join("whisper"));
    }
    places.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third_party").join("whisper").join("Release"));
    places.into_iter().find(|dir| dir.join("whisper-cli.exe").is_file())
}

/// A line of speech: when it starts and ends, in seconds, and what was said.
#[derive(Clone, Debug, PartialEq)]
pub struct Caption {
    pub start: f32,
    pub end: f32,
    pub text: String,
}

/// The speech model `name` in `folder`, downloaded from `url` with Windows' own
/// `curl` when it is not there yet.
pub fn model(folder: &Path, name: &str, url: &str) -> Result<PathBuf, String> {
    let file = folder.join(name);
    if file.is_file() {
        return Ok(file);
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    let partial = folder.join(format!("{name}.part"));
    let done = Command::new("curl.exe")
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-sSL", "--fail", "-o"])
        .arg(&partial)
        .arg(url)
        .status()
        .map_err(|e| format!("Could not start the download: {e}"))?;
    if !done.success() {
        let _ = std::fs::remove_file(&partial);
        return Err("The speech model could not be downloaded".to_owned());
    }
    std::fs::rename(&partial, &file).map_err(|e| e.to_string())?;
    Ok(file)
}

/// 48 kHz stereo sound as 16 kHz mono 16-bit WAV, as whisper.cpp reads it.
fn wav_16k(sound: &[[f32; 2]]) -> Vec<u8> {
    let samples: Vec<i16> = sound.chunks(3).map(|c| (c.iter().map(|s| (s[0] + s[1]) * 0.5).sum::<f32>() / c.len() as f32).clamp(-1.0, 1.0)).map(|v| (v * 32767.0) as i16).collect();
    let data = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(16_000u32.to_le_bytes());
    out.extend(32_000u32.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    samples.iter().for_each(|s| out.extend(s.to_le_bytes()));
    out
}

/// The lines in whisper.cpp's JSON output.
pub fn parse(json: &str) -> Vec<Caption> {
    let Ok(all) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let Some(lines) = all.get("transcription").and_then(|t| t.as_array()) else { return Vec::new() };
    lines
        .iter()
        .filter_map(|line| {
            let offsets = line.get("offsets")?;
            let ms = |key: &str| offsets.get(key).and_then(|v| v.as_f64()).map(|v| (v / 1000.0) as f32);
            let text = line.get("text")?.as_str()?.trim().to_owned();
            (!text.is_empty() && !text.starts_with('[')).then_some(Caption { start: ms("from")?, end: ms("to")?, text })
        })
        .collect()
}

/// What is said in `sound` (48 kHz stereo), by the speech model at `model`, in
/// `language` (a code such as `en`, or `auto`).
pub fn transcribe(sound: &[[f32; 2]], model: &Path, language: &str) -> Result<Vec<Caption>, String> {
    let dir = tools_dir().ok_or("whisper.cpp was not found beside Kaleido Suite")?;
    let stem = std::env::temp_dir().join(format!("kaleido-suite-speech-{}-{}", std::process::id(), sound.len()));
    let wav = stem.with_extension("wav");
    std::fs::write(&wav, wav_16k(sound)).map_err(|e| format!("Could not stage the sound: {e}"))?;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 8));
    let ran = Command::new(dir.join("whisper-cli.exe"))
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .arg("-m")
        .arg(model)
        .arg("-f")
        .arg(&wav)
        .args(["-l", language, "-t", &threads.to_string(), "-oj", "-np", "-of"])
        .arg(&stem)
        .status();
    let _ = std::fs::remove_file(&wav);
    let json = stem.with_extension("json");
    let text = std::fs::read_to_string(&json);
    let _ = std::fs::remove_file(&json);
    match (ran, text) {
        (Ok(status), Ok(text)) if status.success() => Ok(parse(&text)),
        _ => Err("whisper.cpp could not make captions from this sound".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_s_lines_are_read_with_their_times() {
        let json = r#"{"transcription":[{"offsets":{"from":0,"to":2500},"text":" Hello there."},{"offsets":{"from":2500,"to":3000},"text":" [MUSIC]"},{"offsets":{"from":3000,"to":4200},"text":" General Kenobi."}]}"#;
        assert_eq!(parse(json), [Caption { start: 0.0, end: 2.5, text: "Hello there.".to_owned() }, Caption { start: 3.0, end: 4.2, text: "General Kenobi.".to_owned() }]);
        let wav = wav_16k(&[[0.5, 0.5]; 4800]);
        assert_eq!((wav.len(), &wav[..4]), (44 + 1600 * 2, &b"RIFF"[..]));
    }

    #[test]
    fn spoken_words_come_back_as_captions() {
        let tiny = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/whisper/models/ggml-tiny.bin");
        if tools_dir().is_none() || !tiny.is_file() {
            return;
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/whisper-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let spoken = dir.join("spoken.wav");
        let script = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.SetOutputToWaveFile('{}'); $s.Speak('The quick brown fox jumps over the lazy dog.'); $s.Dispose()",
            spoken.display()
        );
        let made = Command::new("powershell").creation_flags(NO_WINDOW).args(["-NoProfile", "-Command", &script]).status().unwrap();
        assert!(made.success() && spoken.is_file());
        let sound = crate::ffmpeg::decode_audio(&spoken, 0).or_else(|| kaleido_engine::decode_full(&spoken, 0).ok()).expect("the spoken file reads");
        let captions = transcribe(&sound, &tiny, "en").unwrap();
        let said = captions.iter().map(|c| c.text.to_lowercase()).collect::<Vec<_>>().join(" ");
        assert!(said.contains("fox") || said.contains("dog"), "{said}");
        assert!(captions.iter().all(|c| c.end > c.start && c.start >= 0.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
