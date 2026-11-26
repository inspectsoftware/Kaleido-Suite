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
        gain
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
/// hold yet. A video clip's sound plays every sound track of its file.
pub fn voices(timeline: &TimelineSpec, cache: &mut SoundCache) -> Vec<Voice> {
    let mut voices = Vec::new();
    let mut add = |file: &Path, stream: usize, start: f32, from: f32, len: f32, gain: f32, fades: (f32, f32), speed: Speed, route: Option<u16>| {
        if gain <= 1e-4 || len <= 0.0 || speed.rate <= 0.0 {
            return;
        }
        let sound = sound(cache, file, stream);
        if !sound.is_empty() {
            voices.push(Voice { sound, at: frames(start), from: frames(from), frames: frames(len), gain, fade_in: frames(fades.0), fade_out: frames(fades.1), speed, route });
        }
    };
    for v in timeline.video_clips.iter().filter(|v| !v.is_photo && v.audio_linked && !v.muted && v.nested.is_none()) {
        for stream in 0..v.audio_streams.max(1) {
            add(&v.path, stream, v.timeline_start, v.source_start, v.duration, v.volume, (v.effects.fade_in, v.effects.fade_out), v.speed, v.route);
        }
    }
    for a in timeline.audio_clips.iter().filter(|a| !a.muted) {
        add(&a.path, a.stream, a.timeline_start, a.source_start, a.duration, a.volume, (a.fade_in, a.fade_out), a.speed, a.route);
    }
    voices.extend(nested_voices(timeline, cache));
    voices
}

/// `voice`, of a nested timeline that starts `offset` frames into the outer one, kept
/// to the outer clip's `window` and made `gain` times as loud. A voice at another speed
/// is kept only whole.
fn placed(mut voice: Voice, offset: i64, window: (usize, usize), gain: f32, route: Option<u16>) -> Option<Voice> {
    voice.route = route;
    let at = voice.at as i64 + offset;
    let (start, end) = ((at.max(window.0 as i64)) as usize, ((at + voice.frames as i64).min(window.1 as i64)).max(0) as usize);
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
    Some(voice)
}

/// The voices of the timelines the clips of `timeline` nest, placed where those clips
/// are.
fn nested_voices(timeline: &TimelineSpec, cache: &mut SoundCache) -> Vec<Voice> {
    let mut found = Vec::new();
    for v in timeline.video_clips.iter().filter(|v| v.audio_linked && !v.muted && v.volume > 1e-4) {
        let Some(inner) = &v.nested else { continue };
        let offset = frames(v.timeline_start) as i64 - frames(v.source_start) as i64;
        let window = (frames(v.timeline_start), frames(v.timeline_start + v.duration));
        found.extend(voices(inner, cache).into_iter().filter_map(|voice| placed(voice, offset, window, v.volume, v.route)));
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
        let voice = Voice { sound, at: 10, from: 20, frames: 50, gain: 0.5, fade_in: 10, fade_out: 10, speed: Speed::default(), route: None };
        assert_eq!(voice.at_frame(9), [0.0, 0.0]);
        assert_eq!(voice.at_frame(10), [0.0, 0.0]);
        assert_eq!(voice.at_frame(15), [0.25, 0.125]);
        assert_eq!(voice.at_frame(30), [0.5, 0.25]);
        assert_eq!(voice.at_frame(60), [0.0, 0.0]);
        let mixed = mix(&[voice.clone(), voice], 70);
        assert_eq!(mixed[30], [1.0, 0.5]);
        assert_eq!(peaks(&[[0.2, -0.7]; 960]), [0.7, 0.7]);

        let ramp: Sound = (0..100).map(|i| [i as f32, 0.0]).collect::<Vec<_>>().into();
        let fast = Voice { sound: ramp.clone(), at: 0, from: 10, frames: 20, gain: 1.0, fade_in: 0, fade_out: 0, speed: Speed { rate: 2.0, ..Speed::default() }, route: None };
        assert_eq!((fast.at_frame(0)[0], fast.at_frame(5)[0]), (10.0, 20.0));
        let back = Voice { speed: Speed { rate: 1.0, reverse: true, curve: None }, ..fast.clone() };
        let plain = Voice { speed: Speed::default(), ..fast };
        let inside = placed(plain.clone(), 100, (105, 112), 0.5, None).unwrap();
        assert_eq!((inside.at, inside.from, inside.frames, inside.gain), (105, 15, 7, 0.5), "a nested sound is cut to its clip");
        assert!(placed(plain, 100, (0, 50), 1.0, None).is_none());
        assert_eq!((back.at_frame(0)[0], back.at_frame(19)[0]), (29.0, 10.0));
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
        let voice = |route: Option<u16>| Voice { sound: one.clone(), at: 0, from: 0, frames: 2000, gain: 0.25, fade_in: 0, fade_out: 0, speed: Speed::default(), route };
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
