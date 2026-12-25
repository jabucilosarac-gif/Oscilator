//! Turns a `Song` into samples. Knows nothing about the GUI or the sound card.

use crate::effects::{EffectChain, Effects};
use crate::music::{SCALES, freq_to_midi, midi_to_freq, next_random};
use crate::sound::{PRESETS, PluckedString, Sound, Waveform};
use std::f32::consts::TAU;

pub const MAX_CHANNELS: usize = 16;
/// Steps in a bar; a step is a sixteenth note.
pub const STEPS: usize = 16;
/// The longest pattern a channel can have, in steps.
pub const MAX_STEPS: usize = 64;
/// The most parts a sequence can have.
pub const MAX_PARTS: usize = 32;
/// Keys of the piano keyboard: two octaves, C to A#.
pub const KEYS: usize = 23;
pub const MIN_FREQ: f32 = 30.0;
pub const MAX_FREQ: f32 = 4000.0;

const VIBRATO_HZ: f32 = 5.5;
/// How far above its note a drum starts, and how long the drop takes in seconds.
const DRUM_DROP: f32 = 3.0;
const DRUM_DROP_TIME: f32 = 0.08;
/// A key sounds at least this long, in seconds, however quickly it is tapped.
const SHORTEST_TAP: f32 = 0.05;

/// Instrument, base note and volume of new channels, in turn.
const STARTERS: [(&str, f32, f32); 6] = [
    ("Bass guitar", 55.0, 0.8),
    ("Guitar", 220.0, 0.6),
    ("Trumpet", 440.0, 0.4),
    ("Kick drum", 55.0, 0.9),
    ("Music box", 880.0, 0.4),
    ("Violin", 329.63, 0.4),
];

#[derive(Clone, Copy, PartialEq)]
pub struct Step {
    pub on: bool,
    /// Offset from the channel's base note, in scale degrees.
    pub degree: i32,
    /// Hold this note into the next step instead of striking a new one there.
    pub join: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Channel {
    /// Stays with the channel when others are removed; unique within a song.
    pub id: usize,
    pub on: bool,
    pub solo: bool,
    pub sound: Sound,
    pub freq: f32,
    pub volume: f32,
    /// true: one continuous tone; false: plays the steps.
    pub hold: bool,
    /// How many of `steps` the pattern uses, 1 to `MAX_STEPS`. Steps past it keep their notes,
    /// so lengthening the pattern again brings them back.
    pub length: usize,
    pub steps: [Step; MAX_STEPS],
    pub effects: Effects,
}

fn preset(name: &str) -> Sound {
    PRESETS.iter().find(|(n, _)| *n == name).unwrap().1
}

impl Channel {
    fn new(id: usize, starter: usize) -> Self {
        let (name, freq, volume) = STARTERS[starter % STARTERS.len()];
        let steps = [Step { on: false, degree: 0, join: false }; MAX_STEPS];
        let (sound, effects) = (preset(name), Effects::default());
        let (on, solo, hold, length) = (false, false, false, STEPS);
        Channel { id, on, solo, sound, freq, volume, hold, length, steps, effects }
    }

    /// Whether step `i` is held into the next one. The last step joins to the first.
    pub fn joined(&self, i: usize) -> bool {
        let next = (i + 1) % self.length;
        i < self.length && self.steps[i].on && self.steps[i].join && self.steps[next].on
    }

    /// Joins every run of neighbouring equal notes into one long note.
    pub fn join_same_notes(&mut self) {
        let first = self.steps[0];
        let pattern = &self.steps[..self.length];
        // Joining across the end of the pattern would hide its start, so that is only done when
        // the whole pattern is one note, which then sounds without a break.
        let whole = pattern.iter().all(|s| s.on && s.degree == first.degree);
        for i in 0..self.length {
            let next = self.steps[(i + 1) % self.length];
            let step = &mut self.steps[i];
            let same = step.on && next.on && step.degree == next.degree;
            step.join |= same && (i + 1 < self.length || whole);
        }
    }

    pub fn separate_notes(&mut self) {
        self.steps.iter_mut().for_each(|s| s.join = false);
    }
}

/// Channels that play together for a while, as one part of a sequence.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Part {
    /// One bit per channel, by its `Channel::id`. None at all makes a pause.
    pub channels: u16,
    pub repeats: u32,
}

impl Part {
    pub fn has(&self, id: usize) -> bool {
        self.channels & (1 << id) != 0
    }
}

/// Parts that are played one after another.
#[derive(Clone, Copy, PartialEq)]
pub struct Sequence {
    /// Off: all channels play together, as if there were no sequence.
    pub on: bool,
    /// Start over after the last part instead of stopping.
    pub repeat: bool,
    /// How many of `parts` are in use.
    pub count: usize,
    pub parts: [Part; MAX_PARTS],
}

impl Sequence {
    pub fn is_active(&self) -> bool {
        self.on && self.count > 0
    }

    pub fn add(&mut self, part: Part) {
        if self.count < MAX_PARTS {
            self.parts[self.count] = part;
            self.count += 1;
        }
    }

    pub fn remove(&mut self, i: usize) {
        self.parts[i..self.count].rotate_left(1);
        self.count -= 1;
    }
}

/// Everything the GUI can change. `Copy`, so the audio thread can take it without allocating.
#[derive(Clone, Copy, PartialEq)]
pub struct Song {
    pub playing: bool,
    pub bpm: f32,
    pub swing: f32,
    pub master: f32,
    /// 0 = C ... 11 = B
    pub root: usize,
    pub scale: usize,
    pub snap: bool,
    /// How many of `channels` are in use. The rest are always off.
    pub count: usize,
    pub channels: [Channel; MAX_CHANNELS],
    pub keyboard: Keyboard,
    pub sequence: Sequence,
}

/// The piano keyboard, played live and independent of the rhythm.
#[derive(Clone, Copy, PartialEq)]
pub struct Keyboard {
    pub sound: Sound,
    pub volume: f32,
    /// MIDI note of the leftmost key, always a C.
    pub lowest: i32,
    /// One bit per key that is held down.
    pub held: u32,
    /// Counts the presses of each key, so that even the quickest tap is noticed.
    pub strikes: [u8; KEYS],
    pub effects: Effects,
}

impl Keyboard {
    pub fn is_held(&self, key: usize) -> bool {
        self.held & (1 << key) != 0
    }

    pub fn freq(&self, key: usize) -> f32 {
        midi_to_freq((self.lowest + key as i32) as f32)
    }
}

impl Song {
    /// Adds an empty channel. Each comes with a different instrument, for variety.
    pub fn add_channel(&mut self) {
        if self.count < MAX_CHANNELS {
            let id = self.channels[self.count].id;
            self.channels[self.count] = Channel { on: true, ..Channel::new(id, self.count) };
            self.count += 1;
        }
    }

    pub fn remove_channel(&mut self, channel: usize) {
        // A new channel may get the same id later, and must not end up in old parts.
        let id = self.channels[channel].id;
        self.sequence.parts.iter_mut().for_each(|part| part.channels &= !(1 << id));
        // The removed one ends up just past the others and keeps its sound while it fades out.
        self.channels[channel..self.count].rotate_left(1);
        self.count -= 1;
        self.channels[self.count].on = false;
    }

    /// Steps in one repeat of a part: its longest pattern, or a bar if it has none.
    pub fn repeat_steps(&self, part: &Part) -> usize {
        let channels = self.channels[..self.count].iter();
        channels.filter(|c| part.has(c.id) && !c.hold).map(|c| c.length).max().unwrap_or(STEPS)
    }

    /// Steps in the whole sequence, played once.
    pub fn sequence_steps(&self) -> usize {
        let parts = &self.sequence.parts[..self.sequence.count];
        parts.iter().map(|part| self.repeat_steps(part) * part.repeats as usize).sum()
    }

    /// The channel's audible frequency, shifted by `degree` scale degrees.
    pub fn freq(&self, channel: usize, degree: i32) -> f32 {
        let scale = &SCALES[self.scale];
        let root = self.root as i32;
        let midi = freq_to_midi(self.channels[channel].freq);
        if self.snap {
            let d = scale.nearest_degree(root, midi) + degree;
            midi_to_freq((root + scale.offset(d)) as f32)
        } else {
            midi_to_freq(midi + scale.offset(degree) as f32)
        }
    }

    pub fn audible(&self, channel: usize) -> bool {
        let any_solo = self.channels.iter().any(|c| c.on && c.solo);
        let c = &self.channels[channel];
        c.on && (c.solo || !any_solo)
    }
}

impl Default for Song {
    fn default() -> Self {
        let mut song = Song {
            playing: false,
            bpm: 110.0,
            swing: 0.0,
            master: 0.6,
            root: 9,
            scale: 0,
            snap: true,
            count: 0,
            channels: std::array::from_fn(|i| Channel::new(i, i)),
            keyboard: Keyboard {
                sound: preset("Electric piano"),
                volume: 0.6,
                lowest: 48,
                held: 0,
                strikes: [0; KEYS],
                effects: Effects::default(),
            },
            sequence: Sequence {
                on: false,
                repeat: true,
                count: 0,
                parts: [Part { channels: 0, repeats: 1 }; MAX_PARTS],
            },
        };
        let patterns: [&[(usize, i32)]; 2] = [
            &[(0, 0), (3, 0), (6, 2), (8, 0), (11, 3), (14, 1)],
            &[(0, 0), (2, 2), (4, 3), (7, 1), (10, 4), (12, 3), (14, 2)],
        ];
        for (ch, pattern) in patterns.into_iter().enumerate() {
            song.add_channel();
            for &(i, degree) in pattern {
                song.channels[ch].steps[i] = Step { on: true, degree, join: false };
            }
        }
        song
    }
}

/// Per-sample easing coefficients of a channel's envelope.
#[derive(Clone, Copy, Default)]
struct Rates {
    attack: f32,
    decay: f32,
    release: f32,
}

/// Coefficient for easing towards a target; after `seconds` about 1% is left to go.
pub fn ease(seconds: f32, sample_rate: f32) -> f32 {
    1.0 - (-4.6 / (seconds * sample_rate)).exp()
}

/// Values every voice needs for a sample.
#[derive(Clone, Copy)]
struct Common {
    sample_rate: f32,
    glide: f32,
    drum_drop: f32,
    /// Current position of the vibrato swing, -1..1.
    vibrato: f32,
}

struct Voice {
    /// The channel this voice plays; see `Channel::id`. Not used by the keyboard.
    id: usize,
    phase: f32,
    freq: f32,
    env: f32,
    volume: f32,
    /// The envelope is still rising to its peak.
    attacking: bool,
    /// The step this voice is playing, if its note is held: counted since playing started, and
    /// its place in the pattern.
    step: Option<(usize, usize)>,
    filter: [f32; 2],
    string: PluckedString,
    /// Remaining pitch drop of a drum hit, from 1 down to 0.
    drop: f32,
    random: u32,
    last_noise: f32,
}

impl Voice {
    fn new(id: usize) -> Self {
        Voice {
            id,
            phase: 0.0,
            freq: 0.0,
            env: 0.0,
            volume: 0.0,
            attacking: false,
            step: None,
            filter: [0.0; 2],
            string: PluckedString::new(),
            drop: 0.0,
            random: 0x2545_F491,
            last_noise: 0.0,
        }
    }

    /// Whether `next` can be skipped, because the voice has faded out and gets no new note.
    fn is_idle(&self, note: Option<(f32, bool)>) -> bool {
        note.is_none() && self.env == 0.0
    }

    /// The next sample. `note` is the frequency to play and whether to strike it anew,
    /// or `None` to let the voice fade out.
    #[inline]
    fn next(
        &mut self,
        note: Option<(f32, bool)>,
        s: &Sound,
        rates: &Rates,
        volume: f32,
        common: &Common,
    ) -> f32 {
        let sr = common.sample_rate;
        let plucked = s.waveform == Waveform::Pluck;
        let drum = s.waveform.is_drum();
        if let Some((target, new_note)) = note {
            if self.env == 0.0 {
                self.volume = volume;
                self.filter = [0.0; 2];
            }
            if self.env < 0.001 || (new_note && (plucked || drum)) {
                self.freq = target;
            } else {
                self.freq += (target - self.freq) * common.glide;
            }
            if new_note {
                self.attacking = true;
                if plucked {
                    self.string.pluck(sr / self.freq, s.tone);
                }
                if drum {
                    (self.drop, self.phase) = (1.0, 0.0);
                }
            }
            if self.attacking {
                self.env += (1.0 - self.env) * rates.attack;
                self.attacking = self.env < 0.99;
            } else {
                // A string decays by itself, so its envelope stays open.
                let sustain = if plucked { 1.0 } else { s.sustain };
                self.env += (sustain - self.env) * rates.decay;
            }
        } else {
            if self.env <= 0.0001 {
                self.env = 0.0;
                return 0.0;
            }
            self.env -= self.env * rates.release;
        }
        self.volume += (volume - self.volume) * common.glide;

        // Full vibrato is about half a semitone each way.
        let mut freq = self.freq * (1.0 + 0.03 * s.vibrato * common.vibrato);
        let mut noise = 0.0;
        if drum {
            freq *= 1.0 + DRUM_DROP * self.drop;
            self.drop -= self.drop * common.drum_drop;
            // The difference of neighbouring random values keeps only the bright part.
            let white = next_random(&mut self.random) as f32 / u32::MAX as f32 * 2.0 - 1.0;
            noise = 0.5 * (white - self.last_noise);
            self.last_noise = white;
        }
        let dt = freq / sr;
        let sample = if plucked {
            // Fades by 60 dB (ln 1000 = 6.9078) over `decay` seconds.
            let loss = (-6.9078 / (freq * s.decay)).exp();
            self.string.next(sr / freq, loss)
        } else {
            let raw = s.waveform.sample(self.phase, dt, self.env, noise);
            if s.tone < 1.0 {
                // The filter opens with the envelope: louder is brighter, as on real instruments.
                // It never closes all the way, since that would drag the pitch flat.
                let cutoff = freq * (2.0 + 40.0 * s.tone * s.tone * self.env);
                let k = 1.0 - (-TAU * cutoff / sr).exp();
                self.filter[0] += (raw - self.filter[0]) * k;
                self.filter[1] += (self.filter[0] - self.filter[1]) * k;
                self.filter[1]
            } else {
                self.filter = [raw; 2];
                raw
            }
        };
        self.phase = (self.phase + dt).fract();
        sample * self.env * self.volume
    }
}

pub struct Engine {
    song: Song,
    // Derived from `song` whenever it changes, so that `next_sample` stays cheap.
    freqs: [[f32; MAX_STEPS]; MAX_CHANNELS],
    audible: [bool; MAX_CHANNELS],
    rates: [Rates; MAX_CHANNELS],
    key_rates: Rates,
    common: Common,
    voices: [Voice; MAX_CHANNELS],
    /// The effects of each channel, in the same order as `voices`.
    chains: [EffectChain; MAX_CHANNELS],
    key_voices: [Voice; KEYS],
    key_chain: EffectChain,
    key_notes: [KeyNote; KEYS],
    /// Steps since playing started. Each channel finds its place in its own pattern from it.
    position: f64,
    /// The part of the sequence being played, and the step it started on. Patterns count from
    /// there.
    part: usize,
    part_start: usize,
    /// The sequence has been played to its end and doesn't start over.
    finished: bool,
    /// The channels of the current part, as in `Part::channels`, and its length in steps.
    /// Without a sequence: all channels, without end.
    part_channels: u16,
    part_steps: usize,
    master: f32,
    vibrato: f32,
}

/// What a key of the keyboard is playing.
#[derive(Clone, Copy, Default)]
struct KeyNote {
    freq: f32,
    /// Struck since the last sample.
    new: bool,
    /// Samples for which the note sounds even if the key is already released.
    minimum: u32,
}

impl Engine {
    pub fn new(sample_rate: f32, song: Song) -> Self {
        let mut engine = Engine {
            song,
            freqs: [[0.0; MAX_STEPS]; MAX_CHANNELS],
            audible: [false; MAX_CHANNELS],
            rates: [Rates::default(); MAX_CHANNELS],
            key_rates: Rates::default(),
            common: Common {
                sample_rate,
                glide: ease(0.02, sample_rate),
                drum_drop: ease(DRUM_DROP_TIME, sample_rate),
                vibrato: 0.0,
            },
            voices: std::array::from_fn(|ch| Voice::new(song.channels[ch].id)),
            chains: std::array::from_fn(|_| EffectChain::new(sample_rate)),
            key_voices: std::array::from_fn(Voice::new),
            key_chain: EffectChain::new(sample_rate),
            key_notes: [KeyNote::default(); KEYS],
            position: 0.0,
            part: 0,
            part_start: 0,
            finished: false,
            part_channels: u16::MAX,
            part_steps: usize::MAX,
            master: song.master,
            vibrato: 0.0,
        };
        for key in (0..KEYS).filter(|key| song.keyboard.is_held(*key)) {
            engine.strike(key);
        }
        engine.apply_song(None);
        engine.load_part();
        engine
    }

    pub fn set_song(&mut self, song: Song) {
        if song == self.song {
            return;
        }
        if song.playing && !self.song.playing {
            self.position = 0.0;
            (self.part, self.part_start, self.finished) = (0, 0, false);
        } else if song.sequence.is_active()
            && (!self.song.sequence.is_active() || self.part >= song.sequence.count)
        {
            // Turned on while playing, or the current part was removed: start with the first.
            (self.part, self.part_start, self.finished) = (0, self.step().0, false);
        }
        // Removing a channel moves the ones after it; their voices and effects move along.
        for (ch, channel) in song.channels.iter().enumerate() {
            if let Some(from) = self.voices.iter().position(|v| v.id == channel.id) {
                self.voices.swap(ch, from);
                self.chains.swap(ch, from);
            }
        }
        let before = std::mem::replace(&mut self.song, song);
        for (ch, (old, new)) in before.channels.iter().zip(&song.channels).enumerate() {
            // A string or a drum is silent until struck, so switching to one strikes it now,
            // even in the middle of a held note.
            let waveform = new.sound.waveform;
            let struck = waveform == Waveform::Pluck || waveform.is_drum();
            if struck && old.id == new.id && old.sound.waveform != waveform {
                self.voices[ch].step = None;
            }
        }
        for key in 0..KEYS {
            if song.keyboard.strikes[key] != before.keyboard.strikes[key] {
                self.strike(key);
            }
        }
        self.apply_song(Some(&before));
        self.load_part();
    }

    /// Looks up what the current part of the sequence plays, and for how long.
    fn load_part(&mut self) {
        let sequence = &self.song.sequence;
        (self.part_channels, self.part_steps) = if self.finished {
            (0, usize::MAX)
        } else if sequence.is_active() {
            let part = &sequence.parts[self.part];
            (part.channels, self.song.repeat_steps(part) * part.repeats as usize)
        } else {
            (u16::MAX, usize::MAX)
        };
    }

    /// Moves on to the next part of the sequence, which starts on `step`.
    fn next_part(&mut self, step: usize) {
        self.part += 1;
        if self.part >= self.song.sequence.count {
            self.part = 0;
            self.finished = !self.song.sequence.repeat;
        }
        self.part_start = step;
        self.load_part();
    }

    fn strike(&mut self, key: usize) {
        let sample_rate = self.common.sample_rate;
        self.key_notes[key] = KeyNote {
            freq: self.song.keyboard.freq(key).min(sample_rate * 0.45),
            new: true,
            minimum: (SHORTEST_TAP * sample_rate) as u32,
        };
    }

    /// Recalculates what depends on the song, but only for the channels that differ from `before`.
    fn apply_song(&mut self, before: Option<&Song>) {
        let song = &self.song;
        let sample_rate = self.common.sample_rate;
        let rates = |sound: &Sound| Rates {
            attack: ease(sound.attack, sample_rate),
            decay: ease(sound.decay, sample_rate),
            release: ease(sound.release, sample_rate),
        };
        self.key_rates = rates(&song.keyboard.sound);
        let key = |song: &Song| (song.root, song.scale, song.snap);
        let before = before.filter(|before| key(before) == key(song));
        for (ch, c) in song.channels.iter().enumerate() {
            self.audible[ch] = song.audible(ch);
            if before.is_some_and(|before| before.channels[ch] == *c) {
                continue;
            }
            self.rates[ch] = rates(&c.sound);
            for (freq, step) in self.freqs[ch].iter_mut().zip(&c.steps) {
                let degree = if c.hold { 0 } else { step.degree };
                *freq = song.freq(ch, degree).clamp(1.0, sample_rate * 0.45);
            }
        }
    }

    /// The number of the current step since playing started, and how far into it we are (0..1).
    /// Swing lengthens the first step of each pair, which delays the second.
    fn step(&self) -> (usize, f32) {
        let pair = (self.position / 2.0).floor();
        let local = (self.position - pair * 2.0) as f32;
        let split = 1.0 + self.song.swing;
        let first = pair as usize * 2;
        let (step, progress) = if local < split {
            (first, local / split)
        } else {
            (first + 1, (local - split) / (2.0 - split))
        };
        // More swing can move us back into the step before, but never out of the current part.
        if step < self.part_start { (self.part_start, 0.0) } else { (step, progress) }
    }

    /// Steps since playing, or the current part of the sequence, started; `step % length` is the
    /// place in a channel's pattern.
    pub fn current_step(&self) -> usize {
        self.step().0 - self.part_start
    }

    /// The part of the sequence that is being played.
    pub fn current_part(&self) -> usize {
        self.part
    }

    /// True once a sequence that doesn't start over has played its last part.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// True once every note, echo and reverb has completely faded out.
    pub fn is_silent(&self) -> bool {
        self.voices.iter().chain(&self.key_voices).all(|v| v.is_idle(None))
            && self.chains.iter().chain([&self.key_chain]).all(EffectChain::is_silent)
    }

    pub fn next_sample(&mut self) -> f32 {
        let (step, progress) = self.step();
        if self.song.playing && step - self.part_start >= self.part_steps {
            self.next_part(step);
        }
        self.common.vibrato = (self.vibrato * TAU).sin();
        self.vibrato = (self.vibrato + VIBRATO_HZ / self.common.sample_rate).fract();

        // The delay follows the tempo.
        let step_seconds = 15.0 / self.song.bpm;
        let mut mix = 0.0;
        for (ch, voice) in self.voices.iter_mut().enumerate() {
            let c = &self.song.channels[ch];
            let s = &c.sound;
            let place = (step - self.part_start) % c.length;
            let gate = self.song.playing
                && self.audible[ch]
                && self.part_channels & (1 << c.id) != 0
                && (c.hold || (c.steps[place].on && (progress < s.length || c.joined(place))));
            let note = gate.then(|| {
                let new_note = match voice.step {
                    None => true,
                    Some((old, was)) => {
                        // The next part of a sequence may start the pattern over.
                        let follows = step == old + 1 && place == (was + 1) % c.length;
                        let held = c.hold || (c.joined(was) && follows);
                        // A held sound that dies away is struck again at the start of the pattern.
                        (old, was) != (step, place) && (!held || (place == 0 && s.fades_out()))
                    }
                };
                (self.freqs[ch][place], new_note)
            });
            voice.step = gate.then_some((step, place));
            let chain = &mut self.chains[ch];
            let sample = if voice.is_idle(note) {
                if chain.is_silent() {
                    continue;
                }
                0.0 // still echoing
            } else {
                voice.next(note, s, &self.rates[ch], c.volume, &self.common)
            };
            mix += chain.process(sample, &c.effects, step_seconds);
        }

        let keyboard = &self.song.keyboard;
        let mut keys = 0.0;
        for (key, voice) in self.key_voices.iter_mut().enumerate() {
            let state = &mut self.key_notes[key];
            let sounding = keyboard.is_held(key) || state.minimum > 0;
            let note = sounding.then_some((state.freq, state.new));
            if voice.is_idle(note) {
                continue;
            }
            state.new = false;
            state.minimum = state.minimum.saturating_sub(1);
            let (sound, volume) = (&keyboard.sound, keyboard.volume);
            keys += voice.next(note, sound, &self.key_rates, volume, &self.common);
        }
        mix += self.key_chain.process(keys, &keyboard.effects, step_seconds);

        if self.song.playing {
            // A step is a sixteenth note: 4 steps per beat.
            self.position += self.song.bpm as f64 * 4.0 / 60.0 / self.common.sample_rate as f64;
        }
        self.master += (self.song.master - self.master) * self.common.glide;
        // tanh gently limits the output when many channels play at once.
        (mix * self.master).tanh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{euclid, note_name};

    const SR: f32 = 48000.0;

    fn one_channel(sound: Sound, freq: f32) -> Song {
        let mut song = Song { playing: true, snap: false, ..Song::default() };
        song.channels.iter_mut().for_each(|c| c.on = false);
        let c = &mut song.channels[0];
        (c.on, c.hold, c.sound, c.freq, c.volume) = (true, true, sound, freq, 0.8);
        song
    }

    fn plain(waveform: Waveform) -> Sound {
        Sound {
            waveform,
            attack: 0.01,
            decay: 2.0,
            sustain: 1.0,
            release: 0.05,
            tone: 1.0,
            vibrato: 0.0,
            length: 0.3,
        }
    }

    fn render(song: Song, seconds: f32) -> Vec<f32> {
        let mut engine = Engine::new(SR, song);
        (0..(seconds * SR) as usize).map(|_| engine.next_sample()).collect()
    }

    /// Finds the period, in samples, at which the signal best matches itself.
    /// Comparing across 8 periods measures it to 1/8 of a sample.
    fn period(signal: &[f32], expected: f32) -> f32 {
        let score = |lag: usize| {
            let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
            for (x, y) in signal.iter().zip(&signal[lag..]) {
                (xy, xx, yy) = (xy + x * y, xx + x * x, yy + y * y);
            }
            xy / (xx * yy).sqrt()
        };
        let lag = ((expected * 7.6) as usize..(expected * 8.4) as usize)
            .max_by(|a, b| score(*a).total_cmp(&score(*b)))
            .unwrap();
        lag as f32 / 8.0
    }

    #[test]
    fn every_waveform_and_preset_is_in_tune_and_audible() {
        let waves = Waveform::ALL.map(|(w, name)| (name, plain(w)));
        for (name, sound) in waves.into_iter().chain(PRESETS) {
            for freq in [55.0, 220.0, 880.0] {
                let out = render(one_channel(sound, freq), 0.6);
                assert!(out.iter().all(|s| s.is_finite()));
                let noisy = matches!(sound.waveform, Waveform::Snare | Waveform::HiHat);
                if !noisy {
                    let expected = SR / freq;
                    let found = period(&out[4800..24000], expected);
                    // 0.3% is 5 cents, about the smallest difference people hear; vibrato adds
                    // its own.
                    let tolerance = 0.125 + expected * (0.003 + 0.03 * sound.vibrato);
                    assert!((found - expected).abs() <= tolerance, "{name} {freq}: {found}");
                }
                let loud = &out[..19200];
                let rms = (loud.iter().map(|s| s * s).sum::<f32>() / loud.len() as f32).sqrt();
                println!("{name:15} {freq:5} rms {rms:.3}");
                assert!((0.03..0.5).contains(&rms), "{name} {freq}: rms {rms}");
            }
        }
    }

    #[test]
    fn steps_start_on_the_beat() {
        let mut song = one_channel(plain(Waveform::Saw), 440.0);
        song.bpm = 120.0; // one step = 0.125 s = 6000 samples
        let c = &mut song.channels[0];
        c.hold = false;
        for (i, s) in c.steps.iter_mut().enumerate() {
            *s = Step { on: i % 4 == 0, degree: 0, join: false };
        }
        let out = render(song, 4.0);
        for (i, step) in out.chunks(6000).enumerate() {
            // Skip a few samples at the edges, where position rounding matters.
            let peak = step[10..5990].iter().fold(0f32, |m, s| m.max(s.abs()));
            assert_eq!(peak > 0.05, i % 4 == 0, "step {i}: {peak}");
        }
    }

    #[test]
    fn full_length_plucks_are_struck_on_every_step() {
        let mut sound = plain(Waveform::Pluck);
        (sound.decay, sound.length) = (0.05, 1.0);
        let mut song = one_channel(sound, 440.0);
        song.bpm = 120.0;
        song.channels[0].hold = false;
        song.channels[0].steps = [Step { on: true, degree: 0, join: false }; MAX_STEPS];
        for (i, step) in render(song, 2.0).chunks(6000).enumerate() {
            let peak = |s: &[f32]| s.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak(&step[100..1000]) > 4.0 * peak(&step[5000..5900]), "step {i}");
        }
    }

    #[test]
    fn joined_notes_sound_as_one() {
        let mut song = one_channel(plain(Waveform::Sine), 440.0);
        song.bpm = 120.0;
        let c = &mut song.channels[0];
        c.hold = false;
        c.steps = std::array::from_fn(|i| Step {
            on: [4, 5, 6, 8].contains(&i),
            degree: 0,
            join: false,
        });
        // Quietest and loudest 5 ms within a range of steps.
        let levels = |song: Song, from: f32, to: f32| {
            let out = render(song, 2.0);
            let part = &out[(from * 6000.0) as usize..(to * 6000.0) as usize];
            let blocks = part.as_chunks::<240>().0;
            let peaks = blocks.iter().map(|b| b.iter().fold(0f32, |m, s| m.max(s.abs())));
            peaks.fold((1f32, 0f32), |(lo, hi), p| (lo.min(p), hi.max(p)))
        };
        assert!(levels(song, 4.2, 6.2).0 < 0.01, "separate notes have gaps");
        song.channels[0].join_same_notes();
        let joins: Vec<_> = (0..STEPS).filter(|i| song.channels[0].joined(*i)).collect();
        assert_eq!(joins, [4, 5]);
        let (low, high) = levels(song, 4.2, 6.2);
        assert!(low > 0.95 * high, "{low} {high}");
        assert!(levels(song, 7.0, 8.0).0 < 0.01, "the joined note still ends");
    }

    #[test]
    fn a_full_bar_of_joined_notes_never_stops() {
        let mut song = one_channel(plain(Waveform::Sine), 440.0);
        song.bpm = 120.0;
        song.channels[0].hold = false;
        song.channels[0].steps = [Step { on: true, degree: 0, join: false }; MAX_STEPS];
        song.channels[0].join_same_notes();
        let out = render(song, 5.0);
        for block in out[4800..].as_chunks::<240>().0 {
            assert!(block.iter().any(|s| s.abs() > 0.3));
        }
    }

    /// Prints how much faster than real time the engine runs, and how long a change takes:
    /// `cargo test speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn speed() {
        let start_song = Song { playing: true, ..Song::default() };
        let mut everything = start_song;
        while everything.count < MAX_CHANNELS {
            everything.add_channel();
        }
        everything.channels.iter_mut().for_each(|c| c.hold = true);
        let mut keys = start_song;
        keys.keyboard.held = (1 << KEYS) - 1;
        let mut effects = everything;
        for c in &mut effects.channels {
            let fx = &mut c.effects;
            (fx.distortion.on, fx.wah.on, fx.chorus.on) = (true, true, true);
            (fx.delay.on, fx.reverb.on) = (true, true);
        }
        for (name, song) in [
            ("two channels", start_song),
            ("two channels and all keys", keys),
            ("all channels", everything),
            ("all channels with every effect", effects),
        ] {
            // The best of several runs is the least disturbed by other programs.
            let best = (0..5).map(|_| {
                let mut engine = Engine::new(SR, song);
                let start = std::time::Instant::now();
                for _ in 0..1000 {
                    engine.set_song(song); // as the audio callback does, every 10 ms
                    for _ in 0..480 {
                        std::hint::black_box(engine.next_sample());
                    }
                }
                10.0 / start.elapsed().as_secs_f32()
            });
            println!("{name}: {:.0}x real time", best.fold(0.0, f32::max));
        }
        let mut song = everything;
        let mut engine = Engine::new(SR, song);
        let start = std::time::Instant::now();
        for _ in 0..10000 {
            song.keyboard.strikes[0] = song.keyboard.strikes[0].wrapping_add(1);
            engine.set_song(song);
        }
        println!("key press: {:.1} us", start.elapsed().as_secs_f32() * 100.0);
    }

    #[test]
    fn drums_drop_in_pitch_and_die_away() {
        for (name, sound) in PRESETS.into_iter().filter(|(_, s)| s.waveform.is_drum()) {
            let out = render(one_channel(sound, 110.0), 1.2);
            let peak = |s: &[f32]| s.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak(&out[..4800]) > 0.15, "{name}");
            assert!(peak(&out[48000..]) < 0.01, "{name}");
            if sound.waveform == Waveform::Drum {
                let crossings = |s: &[f32]| s.windows(2).filter(|w| w[0] * w[1] < 0.0).count();
                assert!(crossings(&out[..2400]) > crossings(&out[9600..12000]), "{name}");
            }
        }
    }

    #[test]
    fn keyboard_plays_chords_without_the_rhythm() {
        let mut song = Song::default(); // not playing
        song.keyboard.sound = plain(Waveform::Sine);
        let mut engine = Engine::new(SR, song);
        let run = |engine: &mut Engine, samples: usize| -> Vec<f32> {
            (0..samples).map(|_| engine.next_sample()).collect()
        };
        let peak = |s: &[f32]| s.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert_eq!(peak(&run(&mut engine, 1000)), 0.0);

        let press = |song: &mut Song, key: usize| {
            song.keyboard.held |= 1 << key;
            song.keyboard.strikes[key] += 1;
        };
        press(&mut song, 21); // A4
        engine.set_song(song);
        let out = run(&mut engine, 24000);
        assert!((period(&out[4800..], SR / 440.0) - SR / 440.0).abs() < 0.3);
        let one = peak(&out[12000..]);
        press(&mut song, 14);
        engine.set_song(song);
        assert!(peak(&run(&mut engine, 24000)[12000..]) > 1.3 * one, "two notes at once");

        song.keyboard.held = 0;
        engine.set_song(song);
        run(&mut engine, 24000);
        assert!(engine.is_silent());

        // A tap that was over before the engine could see the key held.
        song.keyboard.strikes[3] += 1;
        engine.set_song(song);
        assert!(peak(&run(&mut engine, 2400)) > 0.1);
        run(&mut engine, 24000);
        assert!(engine.is_silent());
    }

    #[test]
    fn removing_a_channel_leaves_the_others_playing_on() {
        let mut song = one_channel(plain(Waveform::Sine), 440.0);
        song.add_channel();
        song.channels[2] = Channel { id: song.channels[2].id, ..song.channels[0] };
        song.channels[0].on = false;
        let mut before = Engine::new(SR, song);
        let mut after = Engine::new(SR, song);
        for _ in 0..10000 {
            assert_eq!(before.next_sample(), after.next_sample());
        }
        song.remove_channel(0);
        assert_eq!(song.count, 2);
        after.set_song(song);
        for _ in 0..10000 {
            assert_eq!(before.next_sample(), after.next_sample());
        }
    }

    #[test]
    fn switching_a_held_tone_to_a_string_or_drum_strikes_it() {
        let peak = |s: &[f32]| s.iter().fold(0f32, |m, s| m.max(s.abs()));
        for name in ["Guitar", "Kick drum"] {
            let mut song = one_channel(plain(Waveform::Sine), 220.0);
            let mut engine = Engine::new(SR, song);
            for _ in 0..SR as usize / 2 {
                engine.next_sample();
            }
            song.channels[0].sound = preset(name);
            engine.set_song(song);
            let out: Vec<f32> = (0..4800).map(|_| engine.next_sample()).collect();
            assert!(peak(&out[2400..]) > 0.1, "{name}");
        }
    }

    #[test]
    fn each_channel_repeats_its_own_number_of_steps() {
        let mut song = one_channel(plain(Waveform::Saw), 440.0);
        song.bpm = 120.0; // one step = 6000 samples
        let c = &mut song.channels[0];
        (c.hold, c.length) = (false, 3);
        c.steps = std::array::from_fn(|i| Step { on: i == 0 || i == 3, degree: 0, join: false });
        let out = render(song, 4.0);
        for (i, step) in out.chunks(6000).enumerate() {
            let peak = step[10..5990].iter().fold(0f32, |m, s| m.max(s.abs()));
            assert_eq!(peak > 0.05, i % 3 == 0, "step {i}: {peak}");
        }
    }

    /// Channel 1 plays 440 Hz on the first of 4 steps, channel 2 on the first of 2.
    fn two_patterns() -> Song {
        let mut song = one_channel(plain(Waveform::Saw), 440.0);
        song.bpm = 120.0; // one step = 6000 samples
        for (ch, length) in [(0, 4), (1, 2)] {
            let id = song.channels[ch].id;
            song.channels[ch] = Channel { id, length, hold: false, ..song.channels[0] };
            song.channels[ch].steps =
                std::array::from_fn(|i| Step { on: i == 0, degree: 0, join: false });
        }
        song.sequence.on = true;
        song
    }

    /// The steps on which something is heard.
    fn hits(out: &[f32]) -> Vec<usize> {
        let peak = |s: &[f32]| s[10..5990].iter().fold(0f32, |m, s| m.max(s.abs()));
        let steps = out.chunks(6000).enumerate();
        steps.filter(|(_, step)| peak(step) > 0.05).map(|(i, _)| i).collect()
    }

    #[test]
    fn a_sequence_plays_its_parts_in_turn() {
        let mut song = two_patterns();
        assert_eq!(hits(&render(song, 1.0)), [0, 2, 4, 6], "without parts, all play together");
        song.sequence.add(Part { channels: 0b10, repeats: 3 }); // steps 0-5
        song.sequence.add(Part { channels: 0, repeats: 1 }); // a pause of a bar: 6-21
        song.sequence.add(Part { channels: 0b01, repeats: 2 }); // 22-29
        assert_eq!(song.sequence_steps(), 30);
        // Each part starts at the beginning of its pattern, although 22 is no multiple of 4.
        let once = [0, 2, 4, 22, 26];
        let again = once.map(|step| step + 30);
        assert_eq!(hits(&render(song, 7.5)), [once, again].concat());
        song.sequence.repeat = false;
        assert_eq!(hits(&render(song, 7.5)), once);
        song.sequence.on = false;
        assert_eq!(hits(&render(song, 1.0)), [0, 2, 4, 6]);
    }

    #[test]
    fn a_sequence_can_be_changed_while_it_plays() {
        let mut song = two_patterns();
        song.sequence.repeat = false;
        song.sequence.add(Part { channels: 0b10, repeats: 50 });
        song.sequence.add(Part { channels: 0b01, repeats: 1 });
        let mut engine = Engine::new(SR, song);
        let run = |engine: &mut Engine, steps: usize| {
            (0..steps * 6000).for_each(|_| {
                engine.next_sample();
            });
        };
        run(&mut engine, 5);
        assert_eq!(engine.current_part(), 0);
        song.sequence.parts[0].repeats = 3;
        engine.set_song(song);
        run(&mut engine, 2);
        assert_eq!((engine.current_part(), engine.current_step()), (1, 1));
        song.sequence.remove(1);
        engine.set_song(song);
        assert_eq!((engine.current_part(), engine.current_step()), (0, 0));
        run(&mut engine, 8);
        assert!(engine.is_finished());
        song.playing = false;
        engine.set_song(song);
        song.playing = true;
        engine.set_song(song);
        assert!(!engine.is_finished(), "Play starts it again");

        song.sequence.parts[0].channels = 0b11;
        song.remove_channel(0);
        assert_eq!(song.sequence.parts[0].channels, 0b10, "a removed channel leaves its parts");
    }

    #[test]
    fn a_held_tone_goes_on_from_part_to_part() {
        let mut song = one_channel(plain(Waveform::Sine), 440.0);
        song.sequence.on = true;
        song.sequence.add(Part { channels: 1, repeats: 1 });
        song.bpm = 200.0;
        assert_eq!(render(song, 3.0), {
            song.sequence.on = false;
            render(song, 3.0)
        });
    }

    #[test]
    fn a_one_step_pattern_strikes_on_every_step() {
        let mut sound = plain(Waveform::Pluck);
        (sound.decay, sound.length) = (0.05, 1.0);
        let mut song = one_channel(sound, 440.0);
        song.bpm = 120.0;
        let c = &mut song.channels[0];
        (c.hold, c.length) = (false, 1);
        c.steps[0] = Step { on: true, degree: 0, join: false };
        for (i, step) in render(song, 2.0).chunks(6000).enumerate() {
            let peak = |s: &[f32]| s.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak(&step[100..1000]) > 4.0 * peak(&step[5000..5900]), "step {i}");
        }
    }

    #[test]
    fn notes_join_within_the_pattern_length() {
        let mut c = Song::default().channels[0];
        c.length = 5;
        c.steps = std::array::from_fn(|i| Step { on: i != 2, degree: 0, join: false });
        c.join_same_notes();
        let joins: Vec<_> = (0..MAX_STEPS).filter(|i| c.joined(*i)).collect();
        assert_eq!(joins, [0, 3], "4 does not join across the end to 0");
        c.steps[2].on = true;
        c.join_same_notes();
        let joins: Vec<_> = (0..MAX_STEPS).filter(|i| c.joined(*i)).collect();
        assert_eq!(joins, [0, 1, 2, 3, 4], "the whole pattern is one note");
    }

    #[test]
    fn the_first_hit_is_as_loud_as_the_others() {
        let kick = preset("Kick drum");
        let mut song = one_channel(Sound { decay: 0.1, release: 0.05, ..kick }, 55.0);
        song.bpm = 120.0;
        song.channels[0].hold = false;
        song.channels[0].steps =
            std::array::from_fn(|i| Step { on: i % 8 == 0, degree: 0, join: false });
        let out = render(song, 2.0);
        for (first, second) in out[..2400].iter().zip(&out[48000..]) {
            assert!((first - second).abs() < 0.02, "{first} {second}");
        }
    }

    #[test]
    fn swing_delays_odd_steps() {
        let song = Song { playing: true, swing: 0.5, ..Song::default() };
        let mut engine = Engine::new(SR, song);
        for (position, step) in [(1.4, 0), (1.6, 1), (15.99, 15)] {
            engine.position = position;
            assert_eq!(engine.current_step(), step);
        }
    }

    #[test]
    fn snap_keeps_every_note_in_scale() {
        let mut song = Song::default();
        for (i, scale) in SCALES.iter().enumerate() {
            for root in 0..12 {
                (song.scale, song.root) = (i, root);
                for f in [31.0, 100.0, 261.0, 445.0, 3990.0] {
                    song.channels[0].freq = f;
                    for degree in -7..=7 {
                        let midi = freq_to_midi(song.freq(0, degree));
                        assert!((midi - midi.round()).abs() < 0.01);
                        assert!(scale.contains(root as i32, midi.round() as i32));
                    }
                }
            }
        }
    }

    #[test]
    fn snap_picks_nearest_note() {
        let mut song = Song::default(); // A minor pentatonic
        song.channels[0].freq = 450.0;
        assert_eq!(note_name(song.freq(0, 0)), "A4");
        assert_eq!(note_name(song.freq(0, 1)), "C5");
        assert_eq!(note_name(song.freq(0, -1)), "G4");
    }

    #[test]
    fn full_volume_stays_in_range_and_stop_goes_silent() {
        let mut song = Song { playing: true, master: 1.0, ..Song::default() };
        for c in &mut song.channels {
            (c.on, c.hold, c.volume) = (true, true, 1.0);
        }
        let mut engine = Engine::new(SR, song);
        for _ in 0..SR as usize {
            assert!(engine.next_sample().abs() <= 1.0);
        }
        song.playing = false;
        engine.set_song(song);
        for _ in 0..5 * SR as usize {
            engine.next_sample();
        }
        assert!(engine.is_silent());
        assert_eq!(engine.next_sample(), 0.0);
    }

    #[test]
    fn more_swing_does_not_leave_the_current_part() {
        let mut song = Song { bpm: 120.0, playing: true, ..Song::default() };
        song.channels[0].length = 5; // so that the second part starts on an odd step
        song.sequence.on = true;
        song.sequence.add(Part { channels: 0b01, repeats: 1 });
        song.sequence.add(Part { channels: 0b10, repeats: 1 });
        let mut engine = Engine::new(SR, song);
        while engine.position < 5.2 {
            engine.next_sample();
        }
        assert_eq!((engine.current_part(), engine.current_step()), (1, 0));
        song.swing = 0.5;
        engine.set_song(song);
        let start = engine.voices[1].step;
        while engine.position < 5.9 {
            engine.next_sample();
            assert_eq!((engine.current_part(), engine.current_step()), (1, 0));
            assert!(engine.voices[1].step == start, "the first note is not struck again");
        }
    }

    #[test]
    fn solo_silences_others_only_while_its_channel_is_on() {
        let mut song = Song::default();
        song.channels[1].solo = true;
        assert!(!song.audible(0) && song.audible(1));
        song.channels[1].on = false;
        assert!(song.audible(0) && !song.audible(1));
    }

    #[test]
    fn euclid_has_exact_hit_count() {
        for hits in 0..=16 {
            assert_eq!((0..16).filter(|i| euclid(hits, 16, *i)).count(), hits);
        }
        let four: Vec<_> = (0..16).filter(|i| euclid(4, 16, *i)).collect();
        assert_eq!(four, [0, 4, 8, 12]);
        let three: Vec<_> = (0..7).filter(|i| euclid(3, 7, *i)).collect();
        assert_eq!(three, [0, 3, 5]);
    }
}
