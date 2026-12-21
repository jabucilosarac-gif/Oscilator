//! Turns a `Song` into samples. Knows nothing about the GUI or the sound card.

use crate::music::{SCALES, freq_to_midi, midi_to_freq, next_random};
use crate::sound::{PRESETS, PluckedString, Sound, Waveform};
use std::f32::consts::TAU;

pub const CHANNELS: usize = 6;
pub const STEPS: usize = 16;
pub const MIN_FREQ: f32 = 30.0;
pub const MAX_FREQ: f32 = 4000.0;

const VIBRATO_HZ: f32 = 5.5;
/// How far above its note a drum starts, and how long the drop takes in seconds.
const DRUM_DROP: f32 = 3.0;
const DRUM_DROP_TIME: f32 = 0.08;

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
    pub on: bool,
    pub solo: bool,
    pub sound: Sound,
    pub freq: f32,
    pub volume: f32,
    /// true: one continuous tone; false: plays the steps.
    pub hold: bool,
    pub steps: [Step; STEPS],
}

impl Channel {
    /// Whether step `i` is held into the next one. The last step joins to the first.
    pub fn joined(&self, i: usize) -> bool {
        self.steps[i].on && self.steps[i].join && self.steps[(i + 1) % STEPS].on
    }

    /// Joins every run of neighbouring equal notes into one long note.
    pub fn join_same_notes(&mut self) {
        let first = self.steps[0];
        // Joining across the bar line would hide the start of the bar, so that is only
        // done when the whole bar is one note, which then sounds without a break.
        let whole_bar = self.steps.iter().all(|s| s.on && s.degree == first.degree);
        for i in 0..STEPS {
            let next = self.steps[(i + 1) % STEPS];
            let step = &mut self.steps[i];
            let same = step.on && next.on && step.degree == next.degree;
            step.join |= same && (i + 1 < STEPS || whole_bar);
        }
    }

    pub fn separate_notes(&mut self) {
        self.steps.iter_mut().for_each(|s| s.join = false);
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
    pub channels: [Channel; CHANNELS],
}

impl Song {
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
        let channel = |on, preset: &str, freq, volume, pattern: &[(usize, i32)]| {
            let mut steps = [Step { on: false, degree: 0, join: false }; STEPS];
            for &(i, degree) in pattern {
                steps[i] = Step { on: true, degree, join: false };
            }
            let sound = PRESETS.iter().find(|(name, _)| *name == preset).unwrap().1;
            Channel { on, solo: false, sound, freq, volume, hold: false, steps }
        };
        Song {
            playing: false,
            bpm: 110.0,
            swing: 0.0,
            master: 0.6,
            root: 9,
            scale: 0,
            snap: true,
            channels: [
                channel(true, "Bass guitar", 55.0, 0.8,
                    &[(0, 0), (3, 0), (6, 2), (8, 0), (11, 3), (14, 1)]),
                channel(true, "Guitar", 220.0, 0.6,
                    &[(0, 0), (2, 2), (4, 3), (7, 1), (10, 4), (12, 3), (14, 2)]),
                channel(false, "Trumpet", 440.0, 0.4, &[(2, 0), (6, 0), (10, 2), (14, 1)]),
                channel(false, "Kick drum", 55.0, 0.9, &[(0, 0), (4, 0), (8, 0), (12, 0)]),
                channel(false, "Music box", 880.0, 0.4, &[(0, 0), (6, 3), (12, 2)]),
                channel(false, "Violin", 329.63, 0.4, &[(0, 0), (8, 1)]),
            ],
        }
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
fn ease(seconds: f32, sample_rate: f32) -> f32 {
    1.0 - (-4.6 / (seconds * sample_rate)).exp()
}

struct Voice {
    phase: f32,
    freq: f32,
    env: f32,
    volume: f32,
    /// The envelope is still rising to its peak.
    attacking: bool,
    /// The step this voice is playing, if its note is currently held.
    step: Option<usize>,
    filter: [f32; 2],
    string: PluckedString,
    /// Remaining pitch drop of a drum hit, from 1 down to 0.
    drop: f32,
    random: u32,
    last_noise: f32,
}

pub struct Engine {
    sample_rate: f32,
    song: Song,
    // Derived from `song` whenever it changes, so that `next_sample` stays cheap.
    freqs: [[f32; STEPS]; CHANNELS],
    audible: [bool; CHANNELS],
    rates: [Rates; CHANNELS],
    glide: f32,
    drum_drop: f32,
    voices: [Voice; CHANNELS],
    /// Position in the bar, in steps [0, STEPS).
    position: f64,
    master: f32,
    vibrato: f32,
}

impl Engine {
    pub fn new(sample_rate: f32, song: Song) -> Self {
        let mut engine = Engine {
            sample_rate,
            song,
            freqs: [[0.0; STEPS]; CHANNELS],
            audible: [false; CHANNELS],
            rates: [Rates::default(); CHANNELS],
            glide: ease(0.02, sample_rate),
            drum_drop: ease(DRUM_DROP_TIME, sample_rate),
            voices: std::array::from_fn(|_| Voice {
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
            }),
            position: 0.0,
            master: song.master,
            vibrato: 0.0,
        };
        engine.apply_song();
        engine
    }

    pub fn set_song(&mut self, song: Song) {
        if song == self.song {
            return;
        }
        if song.playing && !self.song.playing {
            self.position = 0.0;
        }
        self.song = song;
        self.apply_song();
    }

    fn apply_song(&mut self) {
        let song = &self.song;
        for ch in 0..CHANNELS {
            self.audible[ch] = song.audible(ch);
            let c = &song.channels[ch];
            self.rates[ch] = Rates {
                attack: ease(c.sound.attack, self.sample_rate),
                decay: ease(c.sound.decay, self.sample_rate),
                release: ease(c.sound.release, self.sample_rate),
            };
            for (freq, step) in self.freqs[ch].iter_mut().zip(&c.steps) {
                let degree = if c.hold { 0 } else { step.degree };
                *freq = song.freq(ch, degree).clamp(1.0, self.sample_rate * 0.45);
            }
        }
    }

    /// The current step and how far into it we are (0..1).
    /// Swing lengthens the first step of each pair, which delays the second.
    fn step(&self) -> (usize, f32) {
        let pair = (self.position / 2.0).floor();
        let local = (self.position - pair * 2.0) as f32;
        let split = 1.0 + self.song.swing;
        let first = pair as usize * 2;
        if local < split {
            (first, local / split)
        } else {
            (first + 1, (local - split) / (2.0 - split))
        }
    }

    pub fn current_step(&self) -> usize {
        self.step().0
    }

    /// True once every note has completely faded out.
    pub fn is_silent(&self) -> bool {
        self.voices.iter().all(|v| v.env == 0.0)
    }

    pub fn next_sample(&mut self) -> f32 {
        let sr = self.sample_rate;
        let glide = self.glide;
        let (step, progress) = self.step();
        let vibrato = (self.vibrato * TAU).sin();
        self.vibrato = (self.vibrato + VIBRATO_HZ / sr).fract();

        let mut mix = 0.0;
        for (ch, voice) in self.voices.iter_mut().enumerate() {
            let c = &self.song.channels[ch];
            let s = &c.sound;
            let rates = &self.rates[ch];
            let plucked = s.waveform == Waveform::Pluck;
            let drum = s.waveform.is_drum();
            let gate = self.song.playing
                && self.audible[ch]
                && (c.hold || (c.steps[step].on && (progress < s.length || c.joined(step))));
            if gate {
                let target = self.freqs[ch][step];
                let new_note = match voice.step {
                    None => true,
                    Some(old) => {
                        let held = c.hold || (c.joined(old) && step == (old + 1) % STEPS);
                        // A held sound that dies away is struck again at the start of every bar.
                        old != step && (!held || (step == 0 && s.fades_out()))
                    }
                };
                voice.step = Some(step);
                if voice.env < 0.001 || (new_note && (plucked || drum)) {
                    voice.freq = target;
                } else {
                    voice.freq += (target - voice.freq) * glide;
                }
                if new_note {
                    voice.attacking = true;
                    if plucked {
                        voice.string.pluck(sr / voice.freq, s.tone);
                    }
                    if drum {
                        (voice.drop, voice.phase) = (1.0, 0.0);
                    }
                }
                if voice.attacking {
                    voice.env += (1.0 - voice.env) * rates.attack;
                    voice.attacking = voice.env < 0.99;
                } else {
                    // A string decays by itself, so its envelope stays open.
                    let sustain = if plucked { 1.0 } else { s.sustain };
                    voice.env += (sustain - voice.env) * rates.decay;
                }
            } else {
                voice.step = None;
                if voice.env <= 0.0001 {
                    voice.env = 0.0;
                    voice.volume = c.volume;
                    voice.filter = [0.0; 2];
                    continue;
                }
                voice.env -= voice.env * rates.release;
            }
            voice.volume += (c.volume - voice.volume) * glide;

            // Full vibrato is about half a semitone each way.
            let mut freq = voice.freq * (1.0 + 0.03 * s.vibrato * vibrato);
            let mut noise = 0.0;
            if drum {
                freq *= 1.0 + DRUM_DROP * voice.drop;
                voice.drop -= voice.drop * self.drum_drop;
                // The difference of neighbouring random values keeps only the bright part.
                let white = next_random(&mut voice.random) as f32 / u32::MAX as f32 * 2.0 - 1.0;
                noise = 0.5 * (white - voice.last_noise);
                voice.last_noise = white;
            }
            let dt = freq / sr;
            let sample = if plucked {
                // Fades by 60 dB (ln 1000 = 6.9078) over `decay` seconds.
                let loss = (-6.9078 / (freq * s.decay)).exp();
                voice.string.next(sr / freq, loss)
            } else {
                let raw = s.waveform.sample(voice.phase, dt, voice.env, noise);
                if s.tone < 1.0 {
                    // The filter opens with the envelope: louder is brighter, as on real instruments.
                    // It never closes all the way, since that would drag the pitch flat.
                    let cutoff = freq * (2.0 + 40.0 * s.tone * s.tone * voice.env);
                    let k = 1.0 - (-TAU * cutoff / sr).exp();
                    voice.filter[0] += (raw - voice.filter[0]) * k;
                    voice.filter[1] += (voice.filter[0] - voice.filter[1]) * k;
                    voice.filter[1]
                } else {
                    voice.filter = [raw; 2];
                    raw
                }
            };
            mix += sample * voice.env * voice.volume;
            voice.phase = (voice.phase + dt).fract();
        }

        if self.song.playing {
            // A step is a sixteenth note: 4 steps per beat.
            self.position += self.song.bpm as f64 * 4.0 / 60.0 / sr as f64;
            self.position %= STEPS as f64;
        }
        self.master += (self.song.master - self.master) * glide;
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
        song.channels[0].steps = [Step { on: true, degree: 0, join: false }; STEPS];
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
            let peaks = part.as_chunks::<240>().0.iter().map(|b| b.iter().fold(0f32, |m, s| m.max(s.abs())));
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
        song.channels[0].steps = [Step { on: true, degree: 0, join: false }; STEPS];
        song.channels[0].join_same_notes();
        let out = render(song, 5.0);
        for block in out[4800..].as_chunks::<240>().0 {
            assert!(block.iter().any(|s| s.abs() > 0.3));
        }
    }

    /// Prints how much faster than real time the engine runs with every channel sounding:
    /// `cargo test speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn speed() {
        let mut song = Song { playing: true, ..Song::default() };
        for c in &mut song.channels {
            (c.on, c.hold) = (true, true);
        }
        let mut engine = Engine::new(SR, song);
        let start = std::time::Instant::now();
        let mut sum = 0.0;
        for _ in 0..60 * 100 {
            engine.set_song(song); // as the audio callback does, every 10 ms
            for _ in 0..480 {
                sum += engine.next_sample();
            }
        }
        std::hint::black_box(sum);
        println!("{:.0}x real time", 60.0 / start.elapsed().as_secs_f32());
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
            assert_eq!(euclid::<16>(hits).iter().filter(|h| **h).count(), hits);
        }
        let four: Vec<_> = (0..16).filter(|i| euclid::<16>(4)[*i]).collect();
        assert_eq!(four, [0, 4, 8, 12]);
    }
}
