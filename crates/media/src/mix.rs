//! The timeline's sound as voices: each audible clip's decoded sound, where it starts,
//! which part of its file it plays, and how loud. Playback mixes them as it goes, so a
//! change of volume or a mute is heard at once; the export mixes them the same way.
use crate::{
    export::{Speed, TimelineSpec},
    plugins::{Chain, MAX_BLOCK, PluginSlot},
};
use kaleido_engine::{SAMPLE_RATE as RATE, decode_full};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub type Sound = Arc<[[f32; 2]]>;

/// The decoded sound of each file and sound track, kept between mixes.
pub type SoundCache = HashMap<(PathBuf, usize), Sound>;

/// The sound of sound track `stream` of `file`, decoded once.
pub fn sound(cache: &mut SoundCache, file: &Path, stream: usize) -> Sound {
    cache
        .entry((file.to_path_buf(), stream))
        .or_insert_with(|| decode_full(file, stream).ok().filter(|s| !s.is_empty()).or_else(|| crate::ffmpeg::decode_audio(file, stream)).unwrap_or_default().into())
        .clone()
}

/// How loud the sound is, a hundred times a second: the largest sample in each step.
pub fn peaks(sound: &[[f32; 2]]) -> Vec<f32> {
    sound.chunks(RATE as usize / 100).map(|chunk| chunk.iter().fold(0.0f32, |most, s| most.max(s[0].abs()).max(s[1].abs()))).collect()
}

/// How far a clip's sound goes down while other clips' sound plays, such as music
/// under a voice.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Duck {
    #[default]
    Off,
    Light,
    Medium,
    Strong,
}

impl Duck {
    pub const ALL: [Duck; 4] = [Duck::Off, Duck::Light, Duck::Medium, Duck::Strong];

    /// The gain it goes down to while other sound plays.
    pub fn floor(self) -> f32 {
        let db = match self {
            Duck::Off => return 1.0,
            Duck::Light => -6.0,
            Duck::Medium => -12.0,
            Duck::Strong => -18.0,
        };
        10f32.powf(db / 20.0)
    }

    pub fn name(self) -> &'static str {
        match self {
            Duck::Off => "Off",
            Duck::Light => "A little · \u{2212}6 dB",
            Duck::Medium => "Halfway · \u{2212}12 dB",
            Duck::Strong => "A lot · \u{2212}18 dB",
        }
    }
}

const DUCK_STEP: usize = RATE as usize / 100;
const DUCK_KEY_EVERY: usize = 8;
const DUCK_HEARD: f32 = 0.01;
const DUCK_ATTACK: f32 = 0.05;
const DUCK_HOLD: f32 = 0.25;
const DUCK_RELEASE: f32 = 0.4;

#[derive(Clone)]
pub struct Voice {
    pub sound: Sound,
    /// The timeline frame it starts at.
    pub at: usize,
    /// The frame of its sound it starts from.
    pub from: usize,
    pub frames: usize,
    pub gain: f32,
    pub fade_in: usize,
    pub fade_out: usize,
    pub speed: Speed,
    /// The chain of plugins it goes through first (its track's, or its bus's), by its
    /// place in the timeline's chains; none sends it straight to the master.
    pub route: Option<u16>,
    /// The sound fades of the nested-sequence clips it plays inside, outermost last.
    pub outer: Vec<Envelope>,
    /// Its gain under other clips' sound, every hundredth of a second of the timeline
    /// from its start; none when it is not lowered.
    pub duck: Option<Arc<[f32]>>,
}

/// A nested-sequence clip's sound fades, in timeline frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Envelope {
    pub start: usize,
    pub end: usize,
    pub fade_in: usize,
    pub fade_out: usize,
}

impl Envelope {
    fn gain_at(&self, frame: usize) -> f32 {
        let mut gain = 1.0;
        if self.fade_in > 0 && frame < self.start + self.fade_in {
            gain *= frame.saturating_sub(self.start) as f32 / self.fade_in as f32;
        }
        if self.fade_out > 0 && frame + self.fade_out > self.end {
            gain *= self.end.saturating_sub(frame) as f32 / self.fade_out as f32;
        }
        gain
    }
}

impl Voice {
    fn gain_at(&self, i: usize) -> f32 {
        let mut gain = self.gain;
        if self.fade_in > 0 && i < self.fade_in {
            gain *= i as f32 / self.fade_in as f32;
        }
        if self.fade_out > 0 && i + self.fade_out > self.frames {
            gain *= (self.frames - i) as f32 / self.fade_out as f32;
        }
        let gain = self.outer.iter().fold(gain, |gain, e| gain * e.gain_at(self.at + i));
        self.duck.as_ref().and_then(|env| env.get((self.at + i) / DUCK_STEP)).map_or(gain, |under| gain * under)
    }

    /// Its sample at timeline frame `frame`, silence outside it.
    pub fn at_frame(&self, frame: usize) -> [f32; 2] {
        let Some(i) = frame.checked_sub(self.at).filter(|i| *i < self.frames) else { return [0.0; 2] };
        let offset = if self.speed == Speed::default() { i } else { (self.speed.offset(i as f32, self.frames as f32) as usize).min((self.frames as f32 * self.speed.rate) as usize) };
        let Some(s) = self.sound.get(self.from + offset) else { return [0.0; 2] };
        let gain = self.gain_at(i);
        [s[0] * gain, s[1] * gain]
    }

    /// Adds it into `out`, whose first sample is timeline frame `first`.
    pub fn add_into(&self, out: &mut [[f32; 2]], first: usize) {
        let start = self.at.max(first);
        let end = (self.at + self.frames).min(first + out.len());
        for frame in start..end {
            let s = self.at_frame(frame);
            out[frame - first][0] += s[0];
            out[frame - first][1] += s[1];
        }
    }

    pub fn end(&self) -> usize {
        self.at + self.frames
    }
}

fn frames(secs: f32) -> usize {
    ((secs.max(0.0) as f64) * RATE as f64).round() as usize
}

/// The voices of the timeline's audible clips, decoding into `cache` what it does not
/// hold yet. A video clip's sound plays every sound track of its file; a clip that
/// ducks is lowered wherever the clips that do not duck are heard.
pub fn voices(timeline: &TimelineSpec, cache: &mut SoundCache) -> Vec<Voice> {
    ducked(clip_voices(timeline, cache))
}

fn clip_voices(timeline: &TimelineSpec, cache: &mut SoundCache) -> Vec<(Voice, Duck)> {
    let mut voices = Vec::new();
    let mut add = |file: &Path, stream: usize, start: f32, from: f32, len: f32, gain: f32, fades: (f32, f32), speed: Speed, route: Option<u16>, duck: Duck| {
        if gain <= 1e-4 || len <= 0.0 || speed.rate <= 0.0 {
            return;
        }
        let sound = sound(cache, file, stream);
        if !sound.is_empty() {
            voices.push((Voice { sound, at: frames(start), from: frames(from), frames: frames(len), gain, fade_in: frames(fades.0), fade_out: frames(fades.1), speed, route, outer: Vec::new(), duck: None }, duck));
        }
    };
    for v in timeline.video_clips.iter().filter(|v| !v.is_photo && v.audio_linked && !v.muted && v.nested.is_none()) {
        for stream in 0..v.audio_streams.max(1) {
            add(&v.path, stream, v.timeline_start, v.source_start, v.duration, v.volume, v.sound_fades, v.speed, v.route, v.duck);
        }
    }
    for a in timeline.audio_clips.iter().filter(|a| !a.muted) {
        add(&a.path, a.stream, a.timeline_start, a.source_start, a.duration, a.volume, (a.fade_in, a.fade_out), a.speed, a.route, a.duck);
    }
    voices.extend(nested_voices(timeline, cache));
    voices
}

fn duck_steps(secs: f32) -> f32 {
    (secs * 100.0).max(1.0)
}

fn loudness_each_step<'a>(voices: impl Iterator<Item = &'a Voice>, first: usize, last: usize) -> Vec<f32> {
    let mut key = vec![0.0f32; last.saturating_sub(first)];
    for voice in voices {
        for step in (voice.at / DUCK_STEP).max(first)..voice.end().div_ceil(DUCK_STEP).min(last) {
            let peak = (step * DUCK_STEP..(step + 1) * DUCK_STEP).step_by(DUCK_KEY_EVERY).map(|frame| voice.at_frame(frame)).fold(0.0f32, |most, s| most.max(s[0].abs()).max(s[1].abs()));
            key[step - first] += peak;
        }
    }
    key
}

fn duck_depth(key: &[f32]) -> Vec<f32> {
    let (attack, hold, release) = (1.0 / duck_steps(DUCK_ATTACK), duck_steps(DUCK_HOLD) as usize, 1.0 / duck_steps(DUCK_RELEASE));
    let (mut down, mut quiet) = (0.0f32, hold + 1);
    key.iter()
        .map(|&loud| {
            quiet = if loud > DUCK_HEARD { 0 } else { quiet + 1 };
            down = if quiet <= hold { (down + attack).min(1.0) } else { (down - release).max(0.0) };
            down
        })
        .collect()
}

fn ducked(voices: Vec<(Voice, Duck)>) -> Vec<Voice> {
    let lowered = || voices.iter().filter(|(_, duck)| *duck != Duck::Off).map(|(v, _)| v);
    let Some(start) = lowered().map(|v| v.at).min() else { return voices.into_iter().map(|(v, _)| v).collect() };
    let last = lowered().map(Voice::end).max().unwrap_or(start).div_ceil(DUCK_STEP);
    let first = (start / DUCK_STEP).saturating_sub((duck_steps(DUCK_HOLD) + duck_steps(DUCK_RELEASE)) as usize);
    let key = loudness_each_step(voices.iter().filter(|(_, duck)| *duck == Duck::Off).map(|(v, _)| v), first, last);
    let depth = duck_depth(&key);
    let mut envelopes: Vec<(Duck, Arc<[f32]>)> = Vec::new();
    voices
        .into_iter()
        .map(|(mut voice, duck)| {
            if duck != Duck::Off {
                let envelope = match envelopes.iter().find(|(d, _)| *d == duck) {
                    Some((_, envelope)) => envelope.clone(),
                    None => {
                        let floor = duck.floor();
                        let envelope: Arc<[f32]> = std::iter::repeat_n(1.0, first).chain(depth.iter().map(|down| 1.0 + (floor - 1.0) * down)).collect();
                        envelopes.push((duck, envelope.clone()));
                        envelope
                    }
                };
                voice.duck = Some(envelope);
            }
            voice
        })
        .collect()
}

/// `voice`, of a nested timeline that starts `offset` frames into the outer one, kept
/// to the outer clip's window, faded by its fades and made `gain` times as loud. A
/// voice at another speed is kept only whole.
fn placed(mut voice: Voice, offset: i64, window: Envelope, gain: f32, route: Option<u16>) -> Option<Voice> {
    voice.route = route;
    let at = voice.at as i64 + offset;
    let (start, end) = ((at.max(window.start as i64)) as usize, ((at + voice.frames as i64).min(window.end as i64)).max(0) as usize);
    if end <= start {
        return None;
    }
    let head = start as i64 - at;
    if head > 0 || end < (at + voice.frames as i64) as usize {
        if voice.speed != Speed::default() {
            return None;
        }
        voice.from += head as usize;
    }
    (voice.at, voice.frames, voice.gain) = (start, end - start, voice.gain * gain);
    let shift = |frame: usize| (frame as i64 + offset).max(0) as usize;
    voice.outer.iter_mut().for_each(|e| (e.start, e.end) = (shift(e.start), shift(e.end)));
    voice.outer.push(window);
    Some(voice)
}

/// The voices of the timelines the clips of `timeline` nest, placed where those clips
/// are.
fn nested_voices(timeline: &TimelineSpec, cache: &mut SoundCache) -> Vec<(Voice, Duck)> {
    let mut found = Vec::new();
    for v in timeline.video_clips.iter().filter(|v| v.audio_linked && !v.muted && v.volume > 1e-4) {
        let Some(inner) = &v.nested else { continue };
        let offset = frames(v.timeline_start) as i64 - frames(v.source_start) as i64;
        let window = Envelope { start: frames(v.timeline_start), end: frames(v.timeline_start + v.duration), fade_in: frames(v.sound_fades.0), fade_out: frames(v.sound_fades.1) };
        let duck = |own: Duck| if v.duck == Duck::Off { own } else { v.duck };
        found.extend(clip_voices(inner, cache).into_iter().filter_map(|(voice, own)| placed(voice, offset, window, v.volume, v.route).map(|voice| (voice, duck(own)))));
    }
    found
}

/// The voices mixed into `frames` samples from the timeline's start.
pub fn mix(voices: &[Voice], frames: usize) -> Vec<[f32; 2]> {
    let mut out = vec![[0.0f32; 2]; frames];
    for voice in voices {
        voice.add_into(&mut out, 0);
    }
    out
}

/// A chain of plugins in the mix, and where its sound goes after: into another chain
/// (a track's into its bus's, always later in the list) or, with none, the master.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChainSpec {
    pub slots: Vec<PluginSlot>,
    pub into: Option<u16>,
}

/// Every plugin of a mix: the chains of tracks and buses, and the master's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InsertSlots {
    pub chains: Vec<ChainSpec>,
    pub master: Vec<PluginSlot>,
}

impl InsertSlots {
    pub fn any(&self) -> bool {
        self.chains.iter().flat_map(|c| &c.slots).chain(&self.master).any(|s| s.enabled)
    }
}

/// The plugins of a mix, made, with the voices run through them a block at a time.
/// Every chain hears every block, silent or not, so the tails of echoes and reverbs
/// play out.
pub struct Inserts {
    slots: InsertSlots,
    chains: Vec<(Chain, Option<u16>)>,
    master: Chain,
    pub problems: Vec<String>,
}

impl Inserts {
    pub fn build(slots: &InsertSlots, rate: f64) -> Inserts {
        let mut problems = Vec::new();
        let mut made = |list: &[PluginSlot]| {
            let chain = Chain::build(list, rate);
            problems.extend(chain.problems.iter().cloned());
            chain
        };
        let chains = slots.chains.iter().map(|c| (made(&c.slots), c.into)).collect();
        let master = made(&slots.master);
        Inserts { slots: slots.clone(), chains, master, problems }
    }

    /// Takes `slots` in place, when they differ from those it was made from only in
    /// parameter values: the plugins hear the new values and keep playing. Otherwise
    /// it changes nothing and says so.
    pub fn update(&mut self, slots: &InsertSlots) -> bool {
        let same = |a: &[PluginSlot], b: &[PluginSlot]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same_but_values(y));
        let fits = self.problems.is_empty()
            && self.slots.chains.len() == slots.chains.len()
            && self.slots.chains.iter().zip(&slots.chains).all(|(a, b)| a.into == b.into && same(&a.slots, &b.slots))
            && same(&self.slots.master, &slots.master);
        if !fits {
            return false;
        }
        let apply = |chain: &mut Chain, old: &[PluginSlot], new: &[PluginSlot]| {
            for (nth, (o, n)) in old.iter().zip(new).filter(|(o, _)| o.enabled).enumerate() {
                for changed in o.params.iter().zip(&n.params).filter(|(before, after)| before.value != after.value).map(|(_, after)| after) {
                    chain.set(nth, changed.id, changed.value);
                }
            }
        };
        for ((chain, _), (old, new)) in self.chains.iter_mut().zip(self.slots.chains.iter().zip(&slots.chains)) {
            apply(chain, &old.slots, &new.slots);
        }
        apply(&mut self.master, &self.slots.master, &slots.master);
        self.slots = slots.clone();
        true
    }

    /// The voices' frames from `first` on, as many as `out` holds (at most a block),
    /// through the chains they are routed to and then the master's.
    pub fn block(&mut self, voices: &[Voice], first: usize, out: &mut [[f32; 2]]) {
        let at = first as f64 / f64::from(RATE);
        let animate = |chain: &mut Chain, slots: &[PluginSlot]| {
            for (nth, slot) in slots.iter().filter(|s| s.enabled).enumerate().filter(|(_, s)| !s.keys.is_empty()) {
                for p in &slot.params {
                    chain.set(nth, p.id, crate::plugins::value_at(&slot.keys, p.id, at, p.value));
                }
            }
        };
        for ((chain, _), spec) in self.chains.iter_mut().zip(&self.slots.chains) {
            animate(chain, &spec.slots);
        }
        animate(&mut self.master, &self.slots.master);
        out.fill([0.0; 2]);
        let mut sends = vec![vec![[0.0f32; 2]; out.len()]; self.chains.len()];
        let end = first + out.len();
        for voice in voices.iter().filter(|v| v.at < end && v.end() > first) {
            match voice.route.and_then(|r| sends.get_mut(usize::from(r))) {
                Some(send) => voice.add_into(send, first),
                None => voice.add_into(out, first),
            }
        }
        for i in 0..self.chains.len() {
            let mut sound = std::mem::take(&mut sends[i]);
            let (chain, into) = &mut self.chains[i];
            chain.process(&mut sound);
            let target = into.and_then(|t| Some(usize::from(t)).filter(|t| *t > i && *t < sends.len())).map_or(&mut *out, |t| sends[t].as_mut_slice());
            for (to, from) in target.iter_mut().zip(&sound) {
                to[0] += from[0];
                to[1] += from[1];
            }
        }
        self.master.process(out);
    }

    /// The voices' first `frames` frames, all through the plugins.
    pub fn render(&mut self, voices: &[Voice], frames: usize) -> Vec<[f32; 2]> {
        let mut out = vec![[0.0f32; 2]; frames];
        for (n, block) in out.chunks_mut(MAX_BLOCK).enumerate() {
            self.block(voices, n * MAX_BLOCK, block);
        }
        out
    }

    pub fn reset(&mut self) {
        self.chains.iter_mut().for_each(|(chain, _)| chain.reset());
        self.master.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_plays_its_part_faded_at_its_ends() {
        let sound: Sound = vec![[1.0, 0.5]; 100].into();
        let voice = Voice { sound, at: 10, from: 20, frames: 50, gain: 0.5, fade_in: 10, fade_out: 10, speed: Speed::default(), route: None, outer: Vec::new(), duck: None };
        assert_eq!(voice.at_frame(9), [0.0, 0.0]);
        assert_eq!(voice.at_frame(10), [0.0, 0.0]);
        assert_eq!(voice.at_frame(15), [0.25, 0.125]);
        assert_eq!(voice.at_frame(30), [0.5, 0.25]);
        assert_eq!(voice.at_frame(60), [0.0, 0.0]);
        let mixed = mix(&[voice.clone(), voice], 70);
        assert_eq!(mixed[30], [1.0, 0.5]);
        assert_eq!(peaks(&[[0.2, -0.7]; 960]), [0.7, 0.7]);

        let ramp: Sound = (0..100).map(|i| [i as f32, 0.0]).collect::<Vec<_>>().into();
        let fast = Voice { sound: ramp.clone(), at: 0, from: 10, frames: 20, gain: 1.0, fade_in: 0, fade_out: 0, speed: Speed { rate: 2.0, ..Speed::default() }, route: None, outer: Vec::new(), duck: None };
        assert_eq!((fast.at_frame(0)[0], fast.at_frame(5)[0]), (10.0, 20.0));
        let back = Voice { speed: Speed { rate: 1.0, reverse: true, curve: None }, ..fast.clone() };
        let plain = Voice { speed: Speed::default(), ..fast };
        let window = |start: usize, end: usize| Envelope { start, end, ..Envelope::default() };
        let inside = placed(plain.clone(), 100, window(105, 112), 0.5, None).unwrap();
        assert_eq!((inside.at, inside.from, inside.frames, inside.gain), (105, 15, 7, 0.5), "a nested sound is cut to its clip");
        assert!(placed(plain.clone(), 100, window(0, 50), 1.0, None).is_none());
        let faded = placed(plain, 100, Envelope { fade_in: 10, ..window(100, 120) }, 1.0, None).unwrap();
        assert_eq!(faded.at_frame(105)[0], 7.5, "the nesting clip's fade in fades its sound");
        let twice = placed(faded, 1000, Envelope { fade_out: 10, ..window(1100, 1120) }, 1.0, None).unwrap();
        assert_eq!((twice.at_frame(1105)[0], twice.at_frame(1115)[0]), (7.5, 12.5), "each nesting clip's fades, where it is");
        assert_eq!((back.at_frame(0)[0], back.at_frame(19)[0]), (29.0, 10.0));
    }

    #[test]
    fn a_video_s_sound_fades_by_its_own_fades_not_its_picture_s() {
        use crate::{correct::Correction, export::VideoClipSpec, fx::{ColorGrade, Effects, SourceColour, Tone, Transform}, retime::Retime};
        let file = PathBuf::from("faded.wav");
        let mut cache = SoundCache::from([((file.clone(), 0), Sound::from(vec![[1.0, 1.0]; RATE as usize * 4]))]);
        let clip = VideoClipSpec { path: file, is_photo: false, timeline_start: 1.0, source_start: 0.0, duration: 2.0, audio_linked: true, volume: 1.0, muted: false, grade: ColorGrade::default(), effects: Effects { fade_in: 1.5, fade_out: 1.5, ..Effects::default() }, sound_fades: (0.5, 0.25), duck: Duck::Off, transform: Transform::default(), track: 0, keys: Vec::new(), transition: None, lut: None, lut_strength: 1.0, tone: Tone::default(), nodes: Vec::new(), show_mask: None, source_colour: SourceColour::Rec709, keyer: None, matte: None, show_matte: false, retime: Retime::Nearest, filters: Vec::new(), cutout: None, graph: None, correction: Correction::default(), footage: None, fps: 25.0, route: None, audio_streams: 1, speed: Speed::default(), proxy: None, nested: None };
        let timeline = TimelineSpec { video_clips: vec![clip], ..TimelineSpec::default() };
        let voices = voices(&timeline, &mut cache);
        assert_eq!(voices.len(), 1);
        let voice = &voices[0];
        assert_eq!((voice.at, voice.frames, voice.fade_in, voice.fade_out), (frames(1.0), frames(2.0), frames(0.5), frames(0.25)));
        let at = |secs: f32| voice.at_frame(frames(secs))[0];
        assert!((at(1.25) - 0.5).abs() < 1e-3, "halfway into its half-second fade in: {}", at(1.25));
        assert!((at(2.0) - 1.0).abs() < 1e-6, "full between its fades, though the picture still fades");
        assert!((at(2.875) - 0.5).abs() < 1e-3, "halfway through its quarter-second fade out: {}", at(2.875));
    }

    #[test]
    fn music_set_to_duck_goes_down_under_a_voice_and_comes_back_after() {
        use crate::export::AudioClipSpec;
        let (music, speech) = (PathBuf::from("music.wav"), PathBuf::from("speech.wav"));
        let mut cache = SoundCache::from([((music.clone(), 0), Sound::from(vec![[0.5, 0.5]; RATE as usize * 6])), ((speech.clone(), 0), Sound::from(vec![[0.5, -0.5]; RATE as usize]))]);
        let clip = |path: &PathBuf, start: f32, len: f32, duck: Duck| AudioClipSpec { path: path.clone(), stream: 0, speed: Speed::default(), timeline_start: start, source_start: 0.0, duration: len, volume: 1.0, muted: false, fade_in: 0.0, fade_out: 0.0, duck, route: None };
        let music_at = |duck: Duck, cache: &mut SoundCache| {
            let timeline = TimelineSpec { audio_clips: vec![clip(&music, 0.0, 6.0, duck), clip(&speech, 2.0, 1.0, Duck::Off)], ..TimelineSpec::default() };
            let voices = voices(&timeline, cache);
            let music = voices.iter().find(|v| v.frames == frames(6.0)).unwrap().clone();
            move |secs: f32| music.at_frame(frames(secs))[0] / 0.5
        };
        let ducked = music_at(Duck::Medium, &mut cache);
        let db = |gain: f32| 20.0 * gain.log10();
        assert!((ducked(1.5) - 1.0).abs() < 1e-6, "full before the voice: {}", ducked(1.5));
        assert!((db(ducked(2.5)) + 12.0).abs() < 0.1, "12 dB down under the voice: {} dB", db(ducked(2.5)));
        assert!((db(ducked(2.95)) + 12.0).abs() < 0.1);
        assert!(ducked(3.1) < 0.3, "still down through the hold: {}", ducked(3.1));
        assert!((ducked(4.5) - 1.0).abs() < 1e-6, "back up well after: {}", ducked(4.5));
        let plain = music_at(Duck::Off, &mut cache);
        assert!([1.5, 2.5, 3.1, 4.5].iter().all(|t| (plain(*t) - 1.0).abs() < 1e-6), "a clip that does not duck is left alone");
        assert_eq!([Duck::Light, Duck::Strong].map(|d| db(d.floor()).round()), [-6.0, -18.0]);
        assert_eq!(Duck::Off.floor(), 1.0);
    }

    #[test]
    fn a_track_s_plugins_feed_its_bus_s_then_the_master_s() {
        let file = Path::new("built-in/mix-gain.clap");
        crate::plugins::gain::install(file);
        let gain = |value: f64| PluginSlot {
            path: file.to_path_buf(),
            id: "test.gain".to_owned(),
            name: "Test Gain".to_owned(),
            params: vec![crate::plugins::Param { id: 7, name: "Gain".to_owned(), min: 0.0, max: 2.0, value }],
            ..PluginSlot::default()
        };
        let one: Sound = vec![[1.0, 1.0]; 2000].into();
        let voice = |route: Option<u16>| Voice { sound: one.clone(), at: 0, from: 0, frames: 2000, gain: 0.25, fade_in: 0, fade_out: 0, speed: Speed::default(), route, outer: Vec::new(), duck: None };
        let slots = InsertSlots { chains: vec![ChainSpec { slots: vec![gain(2.0)], into: Some(1) }, ChainSpec { slots: vec![gain(0.5)], into: None }], master: Vec::new() };
        assert!(slots.any());
        let mut inserts = Inserts::build(&slots, 48_000.0);
        assert!(inserts.problems.is_empty());
        let out = inserts.render(&[voice(Some(0)), voice(Some(1)), voice(None)], 1500);
        assert_eq!(out.len(), 1500);
        assert!(out.iter().all(|s| (s[0] - 0.625).abs() < 1e-5), "0.25 × 2 × 0.5 + 0.25 × 0.5 + 0.25: {:?}", out[700]);
        assert!(!InsertSlots::default().any());
        let mut quieter = slots.clone();
        quieter.chains[1].slots[0].params[0].value = 0.25;
        assert!(inserts.update(&quieter), "a changed value is taken in place");
        let out = inserts.render(&[voice(Some(0)), voice(Some(1)), voice(None)], 1500);
        assert!((out[700][0] - 0.4375).abs() < 1e-5, "0.25 × 2 × 0.25 + 0.25 × 0.25 + 0.25: {:?}", out[700]);
        let mut rising = quieter.clone();
        rising.master.push(gain(1.0));
        rising.master[0].keys = vec![crate::plugins::ParamKey { at: 0.0, id: 7, value: 0.0 }, crate::plugins::ParamKey { at: 1500.0 / 48_000.0, id: 7, value: 2.0 }];
        let mut keyed = Inserts::build(&rising, 48_000.0);
        let out = keyed.render(&[voice(None)], 1536);
        assert!(out[100][0].abs() < 1e-6 && (out[1100][0] - 0.25 * 1024.0 / 1500.0 * 2.0).abs() < 1e-3, "the master's gain follows its keys a block at a time: {} {}", out[100][0], out[1100][0]);
        let mut fewer = quieter.clone();
        fewer.master.push(gain(1.0));
        assert!(!inserts.update(&fewer), "another plugin needs the chain made again");
    }
}
