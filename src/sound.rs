//! What a channel sounds like: waveforms, sound settings and instrument presets.

use crate::music::next_random;
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Waveform {
    Sine,
    Square,
    Saw,
    Triangle,
    /// Sine harmonics, like organ drawbars.
    Organ,
    /// Frequency modulation: a metallic attack that mellows as the note fades.
    Bell,
    /// A simulated plucked string; the engine generates it in `PluckedString`.
    Pluck,
    /// A drum skin: a tone that starts high and drops quickly to its note.
    Drum,
    /// A drum skin with rattling noise on top.
    Snare,
    /// Bright noise without a pitch.
    HiHat,
}

impl Waveform {
    /// The waveforms with a button of their own; drums are chosen as instruments.
    pub const ALL: [(Waveform, &'static str); 7] = [
        (Waveform::Sine, "Sine"),
        (Waveform::Square, "Square"),
        (Waveform::Saw, "Saw"),
        (Waveform::Triangle, "Triangle"),
        (Waveform::Organ, "Organ"),
        (Waveform::Bell, "Bell"),
        (Waveform::Pluck, "Pluck"),
    ];

    pub fn is_drum(self) -> bool {
        matches!(self, Waveform::Drum | Waveform::Snare | Waveform::HiHat)
    }

    /// `phase` is in [0, 1), `dt` is the phase increment per sample, `env` the note's envelope
    /// and `noise` a random value in -1..1, needed only by drums.
    pub fn sample(self, phase: f32, dt: f32, env: f32, noise: f32) -> f32 {
        let sine = |harmonic: f32| {
            // Harmonics above the Nyquist limit would fold back as wrong notes.
            if harmonic * dt < 0.5 { (phase * harmonic * TAU).sin() } else { 0.0 }
        };
        match self {
            Waveform::Sine => sine(1.0),
            Waveform::Triangle => 1.0 - 4.0 * ((phase + 0.25).fract() - 0.5).abs(),
            // Saw and square are naturally louder, so they are turned down to match the others.
            Waveform::Saw => 0.5 * (2.0 * phase - 1.0 - poly_blep(phase, dt)),
            Waveform::Square => {
                let naive = if phase < 0.5 { 1.0 } else { -1.0 };
                0.5 * (naive + poly_blep(phase, dt) - poly_blep((phase + 0.5).fract(), dt))
            }
            Waveform::Organ => {
                0.45 * sine(1.0) + 0.3 * sine(2.0) + 0.2 * sine(3.0) + 0.15 * sine(4.0)
                    + 0.1 * sine(8.0)
            }
            Waveform::Bell => (phase * TAU + 1.2 * env * env * sine(7.0)).sin(),
            Waveform::Pluck => 0.0,
            Waveform::Drum => sine(1.0),
            Waveform::Snare => 0.5 * sine(1.0) + 0.6 * noise,
            Waveform::HiHat => 0.8 * noise,
        }
    }
}

/// Rounds off the jumps in a waveform so high notes don't buzz (aliasing).
fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt;
        2.0 * x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + 2.0 * x + 1.0
    } else {
        0.0
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sound {
    pub waveform: Waveform,
    /// Fade-in, in seconds.
    pub attack: f32,
    /// Time to drop from the peak to `sustain`, in seconds. For `Pluck`, how long the string rings.
    pub decay: f32,
    /// Level while the note is held (0..1).
    pub sustain: f32,
    /// Fade-out after the note ends, in seconds.
    pub release: f32,
    /// Brightness (0..1); 1 leaves the waveform unfiltered.
    pub tone: f32,
    pub vibrato: f32,
    /// Note length as a fraction of a step (0..1).
    pub length: f32,
}

impl Sound {
    /// Whether a held note dies away by itself.
    pub fn fades_out(&self) -> bool {
        self.waveform == Waveform::Pluck || self.sustain < 0.05
    }
}

#[rustfmt::skip]
pub const PRESETS: [(&str, Sound); 18] = {
    use Waveform::*;
    #[allow(clippy::too_many_arguments)] // it only keeps the table below readable
    const fn s(
        waveform: Waveform, attack: f32, decay: f32, sustain: f32, release: f32,
        tone: f32, vibrato: f32, length: f32,
    ) -> Sound {
        Sound { waveform, attack, decay, sustain, release, tone, vibrato, length }
    }
    //                       wave      att   dec  sus  rel   tone  vib  len
    [
        ("Guitar",         s(Pluck,    0.01, 2.5, 1.0, 0.8,  0.5,  0.0, 0.95)),
        ("Bass guitar",    s(Pluck,    0.01, 3.0, 1.0, 0.3,  0.15, 0.0, 0.9)),
        ("Harp",           s(Pluck,    0.01, 4.0, 1.0, 2.0,  0.25, 0.0, 1.0)),
        ("Trumpet",        s(Saw,      0.06, 0.2, 0.8, 0.1,  0.5,  0.2, 0.9)),
        ("Violin",         s(Saw,      0.12, 0.3, 0.9, 0.25, 0.4,  0.4, 1.0)),
        ("Flute",          s(Triangle, 0.08, 0.2, 0.9, 0.15, 0.2,  0.3, 0.95)),
        ("Clarinet",       s(Square,   0.05, 0.2, 0.9, 0.1,  0.35, 0.1, 0.95)),
        ("Organ",          s(Organ,    0.02, 0.1, 1.0, 0.08, 1.0,  0.1, 0.95)),
        ("Electric piano", s(Bell,     0.01, 1.5, 0.0, 0.4,  0.3,  0.0, 0.95)),
        ("Music box",      s(Bell,     0.01, 0.8, 0.0, 1.0,  1.0,  0.0, 0.8)),
        ("Synth bass",     s(Saw,      0.01, 0.4, 0.7, 0.08, 0.4,  0.0, 0.8)),
        ("Synth lead",     s(Square,   0.01, 0.2, 0.7, 0.15, 0.7,  0.2, 0.8)),
        ("Soft pad",       s(Triangle, 0.4,  0.5, 1.0, 1.5,  0.3,  0.2, 1.0)),
        ("Kick drum",      s(Drum,     0.01, 0.4, 0.0, 0.3,  1.0,  0.0, 1.0)),
        ("Tom",            s(Drum,     0.01, 0.7, 0.0, 0.5,  1.0,  0.0, 1.0)),
        ("Snare drum",     s(Snare,    0.01, 0.25, 0.0, 0.2, 1.0,  0.0, 1.0)),
        ("Hi-hat",         s(HiHat,    0.01, 0.12, 0.0, 0.1, 1.0,  0.0, 1.0)),
        ("Plain tone",     s(Sine,     0.01, 0.1, 1.0, 0.1,  1.0,  0.0, 0.6)),
    ]
};

/// Preset name, or "Custom" once any setting differs from every preset.
pub fn preset_name(sound: &Sound) -> &'static str {
    PRESETS.iter().find(|(_, s)| s == sound).map_or("Custom", |(name, _)| name)
}

/// Karplus-Strong string: a burst of noise circulating in a delay line one period long.
pub struct PluckedString {
    line: Vec<f32>,
    write: usize,
    last: f32,
    random: u32,
}

impl PluckedString {
    const LEN: usize = 8192;

    pub fn new() -> Self {
        PluckedString { line: vec![0.0; Self::LEN], write: 0, last: 0.0, random: 0x9E37_79B9 }
    }

    fn at(&mut self, back: usize) -> &mut f32 {
        &mut self.line[(self.write + Self::LEN - back) % Self::LEN]
    }

    /// The averaging filter in `next` adds half a sample, so the line is that much shorter.
    fn delay(period: f32) -> f32 {
        (period - 0.5).clamp(1.0, (Self::LEN - 4) as f32)
    }

    pub fn pluck(&mut self, period: f32, tone: f32) {
        let n = Self::delay(period).ceil() as usize + 1;
        let (mut smooth, mut sum) = (0.0, 0.0);
        for back in 1..=n {
            let noise = next_random(&mut self.random) as f32 / u32::MAX as f32 * 2.0 - 1.0;
            smooth += (noise - smooth) * (0.03 + 0.97 * tone * tone);
            *self.at(back) = smooth;
            sum += smooth;
        }
        // Remove the offset and level the volume, whatever noise we happened to get.
        let mean = sum / n as f32;
        let mut power = 0.0;
        for back in 1..=n {
            *self.at(back) -= mean;
            power += self.at(back).powi(2);
        }
        let gain = 0.6 / (power / n as f32).sqrt().max(1e-6);
        for back in 1..=n {
            *self.at(back) *= gain;
        }
        self.last = 0.0;
    }

    pub fn next(&mut self, period: f32, loss: f32) -> f32 {
        let delay = Self::delay(period);
        let whole = delay as usize;
        let fraction = delay - whole as f32;
        let out = *self.at(whole) * (1.0 - fraction) + *self.at(whole + 1) * fraction;
        *self.at(0) = 0.5 * (out + self.last) * loss;
        self.last = out;
        self.write = (self.write + 1) % Self::LEN;
        out
    }
}
