//! Lightweight WASAPI shared-mode audio playback for Suite timeline preview.
//! Keeps a persistent low-latency WASAPI render stream alive while active so
//! pressing Play outputs audio immediately without Windows stream-start fade-in,
//! and publishes an atomic playback clock so video stays in lockstep with audio.
use crate::{
    mix::{InsertSlots, Inserts, Voice},
    plugins::MAX_BLOCK,
};
use kaleido_engine::SAMPLE_RATE as RATE;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
};

const MODE_IDLE: u32 = 0;
const MODE_PLAYING: u32 = 1;
const MODE_FINISHED: u32 = 2;
const MODE_NO_AUDIO: u32 = 3;

/// Live playback state reported by `AudioClock` for a given playback generation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioClockState {
    /// Audio is still decoding, mixing, or starting for this generation.
    Pending,
    /// Audio is actively playing; contains the heard timeline position in seconds.
    Playing(f32),
    /// Audio reached the end of the mixed timeline buffer.
    Finished,
    /// Timeline has no audible audio (or no output device); drive playback from wall clock.
    NoAudio,
}

#[derive(Default)]
struct ClockInner {
    token: u64,
    mode: u32,
    heard_frame: u64,
}

/// Monotonic master clock shared between the WASAPI playback thread and the Suite UI.
/// Updates from older playback tokens can never overwrite a newer token's state.
#[derive(Default)]
pub struct AudioClock {
    inner: Mutex<ClockInner>,
}

impl AudioClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self, expected_token: u64) -> AudioClockState {
        let Ok(inner) = self.inner.lock() else {
            return AudioClockState::NoAudio;
        };
        if inner.token != expected_token {
            return AudioClockState::Pending;
        }
        match inner.mode {
            MODE_PLAYING => AudioClockState::Playing(inner.heard_frame as f32 / RATE as f32),
            MODE_FINISHED => AudioClockState::Finished,
            MODE_NO_AUDIO => AudioClockState::NoAudio,
            _ => AudioClockState::Pending,
        }
    }

    pub fn set_playing(&self, token: u64, heard_frame: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            if token >= inner.token {
                inner.token = token;
                inner.mode = MODE_PLAYING;
                inner.heard_frame = heard_frame;
            }
        }
    }

    pub fn set_finished(&self, token: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            if token >= inner.token {
                inner.token = token;
                inner.mode = MODE_FINISHED;
            }
        }
    }

    pub fn set_no_audio(&self, token: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            if token >= inner.token {
                inner.token = token;
                inner.mode = MODE_NO_AUDIO;
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.mode = MODE_IDLE;
        }
    }
}

enum Cmd {
    Play { token: u64, voices: Arc<[Voice]>, start_frame: usize, end_frame: usize, effects: InsertSlots },
    Mix { voices: Arc<[Voice]>, end_frame: usize, effects: InsertSlots },
    Silence,
}

/// The mix's plugins as the playing thread runs them: made there, fed a block at a
/// time, and started over when playing jumps.
#[derive(Default)]
struct Effects {
    slots: InsertSlots,
    inserts: Option<Inserts>,
    block: Vec<[f32; 2]>,
    at: usize,
    ready: bool,
}

impl Effects {
    fn set(&mut self, slots: InsertSlots) {
        if slots != self.slots && self.inserts.as_mut().is_some_and(|inserts| inserts.update(&slots)) {
            self.slots = slots;
            return;
        }
        if slots != self.slots {
            self.inserts = slots.any().then(|| Inserts::build(&slots, f64::from(RATE)));
            self.slots = slots;
            self.ready = false;
        }
    }

    fn frame(&mut self, voices: &[Voice], frame: usize) -> [f32; 2] {
        let Some(inserts) = &mut self.inserts else {
            return voices.iter().fold([0.0, 0.0], |sum, voice| {
                let s = voice.at_frame(frame);
                [sum[0] + s[0], sum[1] + s[1]]
            });
        };
        let end = self.at + self.block.len();
        if !self.ready || frame < self.at || frame >= end {
            let start = if self.ready && frame >= end && frame < end + 4 {
                end
            } else {
                inserts.reset();
                frame
            };
            self.block.resize(MAX_BLOCK, [0.0; 2]);
            inserts.block(voices, start, &mut self.block);
            (self.at, self.ready) = (start, true);
        }
        self.block[frame - self.at]
    }
}

enum StreamState {
    Paused,
    Playing { token: u64, voices: Arc<[Voice]>, start_frame: usize, end_frame: usize, pos: f64 },
}

/// Persistent WASAPI audio output stream for instant-start, clock-synced Suite playback.
pub struct AudioPlayer {
    stop: Arc<AtomicBool>,
    pending: Arc<Mutex<Vec<Cmd>>>,
    clock: Arc<AudioClock>,
    thread: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    /// Starts the persistent WASAPI output thread in a warm paused state.
    pub fn new(clock: Arc<AudioClock>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(Mutex::new(Vec::new()));
        let stop_flag = stop.clone();
        let pending_bg = pending.clone();
        let clock_bg = clock.clone();
        let thread = std::thread::Builder::new()
            .name("suite-audio".into())
            .spawn(move || {
                let _ = run_playback(&pending_bg, &clock_bg, &stop_flag);
            })
            .ok();
        Self { stop, pending, clock, thread }
    }

    /// Plays `voices` from timeline frame `start_frame` until `end_frame`, on the
    /// stream that is already open.
    pub fn play(&self, token: u64, voices: Arc<[Voice]>, start_frame: usize, end_frame: usize, effects: InsertSlots) {
        self.send(Cmd::Play { token, voices, start_frame, end_frame, effects });
    }

    /// Goes on playing from where it is, with `voices` in place of the ones it had: a
    /// change of volume, a mute or a trim is heard within a few milliseconds.
    pub fn remix(&self, voices: Arc<[Voice]>, end_frame: usize, effects: InsertSlots) {
        self.send(Cmd::Mix { voices, end_frame, effects });
    }

    fn send(&self, cmd: Cmd) {
        if let Ok(mut queue) = self.pending.lock() {
            queue.push(cmd);
        }
    }

    /// Immediately silences playback without tearing down the WASAPI stream.
    pub fn pause(&self) {
        self.clock.clear();
        self.silence();
    }

    /// Silences the WASAPI stream without clearing `clock` (used when switching to silent/muted playback).
    pub fn silence(&self) {
        self.send(Cmd::Silence);
    }

    /// Returns true if the background WASAPI thread is still running.
    pub fn is_alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.clock.clear();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe fn write_frames(
    ptr: *mut u8,
    frames: usize,
    out_channels: usize,
    bytes_per_sample: usize,
    is_float: bool,
    step: f64,
    state: &mut StreamState,
    effects: &mut Effects,
) {
    unsafe {
        for i in 0..frames {
            let frame = match state {
                StreamState::Paused => [0.0f32, 0.0f32],
                StreamState::Playing { voices, pos, .. } => {
                    let frame = *pos as usize;
                    *pos += step;
                    effects.frame(voices, frame)
                }
            };
            let base = ptr.add(i * out_channels * bytes_per_sample);
            if is_float && bytes_per_sample == 4 {
                let out = std::slice::from_raw_parts_mut(base as *mut f32, out_channels);
                out[0] = frame[0].clamp(-1.0, 1.0);
                if out_channels > 1 {
                    out[1] = frame[1].clamp(-1.0, 1.0);
                }
                for ch in 2..out_channels {
                    out[ch] = 0.0;
                }
            } else if !is_float && bytes_per_sample == 2 {
                let out = std::slice::from_raw_parts_mut(base as *mut i16, out_channels);
                out[0] = (frame[0].clamp(-1.0, 1.0) * 32767.0) as i16;
                if out_channels > 1 {
                    out[1] = (frame[1].clamp(-1.0, 1.0) * 32767.0) as i16;
                }
                for ch in 2..out_channels {
                    out[ch] = 0;
                }
            }
        }
    }
}

fn run_playback(
    pending: &Mutex<Vec<Cmd>>,
    clock: &AudioClock,
    stop: &AtomicBool,
) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix_ptr = client.GetMixFormat()?;
        let mix = *mix_ptr;
        let out_rate = mix.nSamplesPerSec.max(1);
        let out_channels = mix.nChannels.max(1) as usize;
        let is_float = if mix.wFormatTag == 0xFFFE {
            (*(mix_ptr as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 == 3
        } else {
            mix.wFormatTag == 3
        };
        let bytes_per_sample = (mix.wBitsPerSample / 8).max(1) as usize;

        let mut default_period = 0i64;
        let mut min_period = 0i64;
        let _ = client.GetDevicePeriod(Some(&mut default_period), Some(&mut min_period));
        let buf_hns = (default_period * 3).clamp(250_000, 400_000);
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, buf_hns, 0, mix_ptr, None);
        CoTaskMemFree(Some(mix_ptr as _));
        init?;

        let buffer_frames = client.GetBufferSize()? as usize;
        let render: IAudioRenderClient = client.GetService()?;
        let step = RATE as f64 / out_rate as f64;
        let period_frames = (((default_period.max(100_000) as f64) / 10_000_000.0) * out_rate as f64).ceil() as usize;
        let idle_cushion = period_frames.clamp(1, (buffer_frames / 2).max(1));

        let mut state = StreamState::Paused;
        let mut effects = Effects::default();
        if buffer_frames > 0 {
            let prefill = idle_cushion.min(buffer_frames);
            let ptr = render.GetBuffer(prefill as u32)?;
            write_frames(ptr, prefill, out_channels, bytes_per_sample, is_float, step, &mut state, &mut effects);
            render.ReleaseBuffer(prefill as u32, 0)?;
        }
        client.Start()?;

        while !stop.load(Ordering::Relaxed) {
            let commands = pending.lock().map(|mut queue| std::mem::take(&mut *queue)).unwrap_or_default();
            for cmd in commands {
                match cmd {
                    Cmd::Play { token, voices, start_frame, end_frame, effects: slots } => {
                        effects.set(slots);
                        effects.ready = false;
                        state = StreamState::Playing { token, voices, start_frame, end_frame, pos: start_frame as f64 };
                    }
                    Cmd::Mix { voices: new, end_frame: new_end, effects: slots } => {
                        effects.set(slots);
                        if let StreamState::Playing { voices, end_frame, .. } = &mut state {
                            (*voices, *end_frame) = (new, new_end);
                        }
                    }
                    Cmd::Silence => state = StreamState::Paused,
                }
            }
            let padding = client.GetCurrentPadding()? as usize;
            let avail = buffer_frames.saturating_sub(padding);
            match &mut state {
                StreamState::Paused => {
                    if padding < idle_cushion && avail > 0 {
                        let to_write = (idle_cushion - padding).min(avail);
                        let ptr = render.GetBuffer(to_write as u32)?;
                        write_frames(ptr, to_write, out_channels, bytes_per_sample, is_float, step, &mut state, &mut effects);
                        render.ReleaseBuffer(to_write as u32, 0)?;
                    }
                }
                StreamState::Playing { .. } => {
                    let written = if avail > 0 {
                        let ptr = render.GetBuffer(avail as u32)?;
                        write_frames(ptr, avail, out_channels, bytes_per_sample, is_float, step, &mut state, &mut effects);
                        render.ReleaseBuffer(avail as u32, 0)?;
                        avail
                    } else {
                        0
                    };
                    if let StreamState::Playing { token, start_frame, end_frame, pos, .. } = &state {
                        let buffered = padding + written;
                        let heard = (*pos - buffered as f64 * step).max(*start_frame as f64);
                        if heard >= *end_frame as f64 {
                            clock.set_finished(*token);
                            state = StreamState::Paused;
                        } else {
                            clock.set_playing(*token, heard as u64);
                        }
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let _ = client.Stop();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_clock_tracks_generation_and_modes() {
        let clock = AudioClock::new();
        assert_eq!(clock.state(1), AudioClockState::Pending);
        clock.set_playing(1, RATE as u64 * 2);
        assert_eq!(clock.state(1), AudioClockState::Playing(2.0));
        assert_eq!(clock.state(2), AudioClockState::Pending);
        clock.set_no_audio(2);
        assert_eq!(clock.state(2), AudioClockState::NoAudio);
        clock.set_playing(1, RATE as u64 * 3);
        assert_eq!(clock.state(2), AudioClockState::NoAudio);
        clock.set_finished(2);
        assert_eq!(clock.state(2), AudioClockState::Finished);
        clock.clear();
        assert_eq!(clock.state(2), AudioClockState::Pending);
    }
}
