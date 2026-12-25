//! Effects on everything that is heard, in this order: distortion, wah, chorus, delay, reverb.
//! `Effects` holds the settings and is part of the song; `EffectChain` applies them.

use crate::engine::ease;
use std::f32::consts::{PI, TAU};

/// Kinds of distortion.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drive {
    /// Soft, round clipping, like an amplifier turned up too far.
    Overdrive,
    /// Hard clipping: brighter and harsher.
    Crunch,
    /// Very high gain, clipped unevenly, which buzzes.
    Fuzz,
    /// Fewer levels and a lower sample rate, like early digital sound.
    Bitcrush,
}

impl Drive {
    pub const ALL: [(Drive, &'static str); 4] = [
        (Drive::Overdrive, "Overdrive"),
        (Drive::Crunch, "Crunch"),
        (Drive::Fuzz, "Fuzz"),
        (Drive::Bitcrush, "Bitcrusher"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(drive, _)| *drive == self).map_or("", |(_, name)| name)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Distortion {
    pub on: bool,
    pub kind: Drive,
    pub drive: f32,
    /// Dark to bright (0..1).
    pub tone: f32,
    /// How much of the distorted sound is heard (0..1); the rest is the clean sound.
    pub mix: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Wah {
    pub on: bool,
    /// Follows how loud the playing is, instead of sweeping by itself.
    pub touch: bool,
    /// Sweeps per second.
    pub speed: f32,
    pub mix: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Chorus {
    pub on: bool,
    pub depth: f32,
    pub mix: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Delay {
    pub on: bool,
    /// Time between echoes, in steps (sixteenth notes), so that they stay in time.
    pub steps: u32,
    /// How much of each echo comes back again (0..0.9).
    pub feedback: f32,
    /// Loudness of the echoes.
    pub mix: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Reverb {
    pub on: bool,
    /// Small room to large hall (0..1).
    pub size: f32,
    pub mix: f32,
}

/// The delay times on offer, in steps.
pub const DELAY_TIMES: [(&str, u32); 6] = [
    ("1/16 note", 1),
    ("1/8 note", 2),
    ("Dotted 1/8", 3),
    ("1/4 note", 4),
    ("Dotted 1/4", 6),
    ("1/2 note", 8),
];

/// The longest delay: 8 steps at the slowest tempo, 40 BPM.
const MAX_DELAY_SECONDS: f32 = 3.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Effects {
    pub distortion: Distortion,
    pub wah: Wah,
    pub chorus: Chorus,
    pub delay: Delay,
    pub reverb: Reverb,
}

impl Effects {
    pub fn count_on(&self) -> usize {
        let on = [self.distortion.on, self.wah.on, self.chorus.on, self.delay.on, self.reverb.on];
        on.iter().filter(|on| **on).count()
    }
}

impl Default for Effects {
    fn default() -> Self {
        Effects {
            distortion: Distortion {
                on: false,
                kind: Drive::Overdrive,
                drive: 0.5,
                tone: 0.6,
                mix: 1.0,
            },
            wah: Wah { on: false, touch: false, speed: 1.5, mix: 1.0 },
            chorus: Chorus { on: false, depth: 0.5, mix: 0.5 },
            delay: Delay { on: false, steps: 3, feedback: 0.4, mix: 0.4 },
            reverb: Reverb { on: false, size: 0.6, mix: 0.3 },
        }
    }
}

/// Moves `value` a step towards `target`, landing on it exactly once close, and returns it.
fn approach(value: &mut f32, target: f32, rate: f32) -> f32 {
    *value += (target - *value) * rate;
    if (*value - target).abs() < 1e-4 {
        *value = target;
    }
    *value
}

/// Sets values too small to matter to 0. Tiny "denormal" numbers slow the processor down a lot.
fn flush(value: &mut f32) {
    if value.abs() < 1e-20 {
        *value = 0.0;
    }
}

/// Uneven clipping: the negative half clips earlier, which adds the buzz of a fuzz pedal.
fn fuzz(v: f32) -> f32 {
    if v >= 0.0 { 1.0 - (-v).exp() } else { -0.6 * (1.0 - (v / 0.6).exp()) }
}

/// Remembers the last samples, to read them back after any delay.
struct Line {
    samples: Vec<f32>,
    write: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Line { samples: vec![0.0; len.max(4)], write: 0 }
    }

    fn len(&self) -> usize {
        self.samples.len()
    }

    fn clear(&mut self) {
        self.samples.fill(0.0);
    }

    fn push(&mut self, sample: f32) {
        self.samples[self.write] = sample;
        self.write = (self.write + 1) % self.len();
    }

    /// The sample pushed `delay` samples ago (at least 1), between samples if need be.
    fn read(&self, delay: f32) -> f32 {
        let len = self.len();
        let delay = delay.clamp(1.0, (len - 2) as f32);
        let whole = delay as usize;
        let fraction = delay - whole as f32;
        let at = |back: usize| self.samples[(self.write + len - back) % len];
        at(whole) * (1.0 - fraction) + at(whole + 1) * fraction
    }
}

/// A feedback loop of one fixed length that softens on every round, as sound does in a room.
struct Comb {
    samples: Vec<f32>,
    at: usize,
    damped: f32,
}

impl Comb {
    fn next(&mut self, input: f32, feedback: f32) -> f32 {
        const DAMPING: f32 = 0.2;
        let out = self.samples[self.at];
        self.damped = out * (1.0 - DAMPING) + self.damped * DAMPING;
        flush(&mut self.damped);
        self.samples[self.at] = input + self.damped * feedback;
        self.at = (self.at + 1) % self.samples.len();
        out
    }
}

/// Smears the sound in time without changing its color.
struct Allpass {
    samples: Vec<f32>,
    at: usize,
}

impl Allpass {
    fn next(&mut self, input: f32) -> f32 {
        let stored = self.samples[self.at];
        self.samples[self.at] = input + stored * 0.5;
        self.at = (self.at + 1) % self.samples.len();
        stored - input
    }
}

/// How long an effect has been silent, both what goes in and what comes out, to know when its
/// echoes have died away.
struct Tail {
    quiet: u32,
}

impl Tail {
    fn new() -> Self {
        Tail { quiet: u32::MAX }
    }

    fn update(&mut self, input: f32, out: f32) {
        let silent = input.abs() < 1e-5 && out.abs() < 1e-5;
        self.quiet = if silent { self.quiet.saturating_add(1) } else { 0 };
    }

    fn is_over(&self, samples: f32) -> bool {
        self.quiet as f32 > samples
    }
}

/// Applies `Effects` to the mix, sample by sample. Allocates only when it is created.
pub struct EffectChain {
    sample_rate: f32,
    /// Every effect is off and silent, so the sound passes straight through.
    bypassed: bool,
    /// Easing for turning effects on and off without a click.
    glide: f32,

    /// How much of the distorted sound is heard; 0 when off.
    drive_wet: f32,
    /// The tone setting `tone_rate` was calculated for.
    tone_setting: f32,
    tone_rate: f32,
    tone: f32,
    /// Last input and output of the filter that removes any offset.
    offset: [f32; 2],
    offset_rate: f32,
    crushed: f32,
    crush_count: f32,

    wah_wet: f32,
    wah_phase: f32,
    /// How loud the input is, for the touch wah.
    level: f32,
    level_up: f32,
    level_down: f32,
    band: [f32; 2],

    chorus_wet: f32,
    chorus_phase: f32,
    chorus: Line,

    /// How much new sound goes into the delay. When it is off, its echoes still ring out.
    delay_in: f32,
    /// In samples.
    delay_time: f32,
    delay_glide: f32,
    echo: f32,
    echo_rate: f32,
    delay: Line,
    delay_tail: Tail,

    reverb_in: f32,
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
    reverb_tail: Tail,
    /// How long the reverb must be quiet to count as over, in samples.
    reverb_length: f32,
}

impl EffectChain {
    pub fn new(sample_rate: f32) -> Self {
        // The room of the well-known "Freeverb", measured at 44.1 kHz.
        const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
        const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
        let scaled = |len: usize| ((len as f32 * sample_rate / 44100.0) as usize).max(1);
        let lowpass = |cutoff: f32| 1.0 - (-TAU * cutoff / sample_rate).exp();
        EffectChain {
            sample_rate,
            bypassed: true,
            glide: ease(0.02, sample_rate),
            drive_wet: 0.0,
            tone_setting: -1.0,
            tone_rate: 1.0,
            tone: 0.0,
            offset: [0.0; 2],
            offset_rate: 1.0 - TAU * 20.0 / sample_rate,
            crushed: 0.0,
            crush_count: 0.0,
            wah_wet: 0.0,
            wah_phase: 0.0,
            level: 0.0,
            level_up: ease(0.005, sample_rate),
            level_down: ease(0.15, sample_rate),
            band: [0.0; 2],
            chorus_wet: 0.0,
            chorus_phase: 0.0,
            chorus: Line::new((0.03 * sample_rate) as usize),
            delay_in: 0.0,
            delay_time: 0.0,
            delay_glide: ease(0.2, sample_rate),
            echo: 0.0,
            echo_rate: lowpass(4000.0_f32.min(sample_rate * 0.45)),
            delay: Line::new((MAX_DELAY_SECONDS * sample_rate) as usize + 4),
            delay_tail: Tail::new(),
            reverb_in: 0.0,
            combs: COMBS
                .map(|len| Comb { samples: vec![0.0; scaled(len)], at: 0, damped: 0.0 })
                .into(),
            allpasses: ALLPASSES
                .map(|len| Allpass { samples: vec![0.0; scaled(len)], at: 0 })
                .into(),
            reverb_tail: Tail::new(),
            reverb_length: 2.0 * scaled(COMBS[7]) as f32,
        }
    }

    /// The next sample of the mix with the effects applied. `step_seconds`, the length of a
    /// step, sets the delay time. With every effect off, `x` comes back unchanged.
    pub fn process(&mut self, x: f32, effects: &Effects, step_seconds: f32) -> f32 {
        let any_on = effects.count_on() > 0;
        if self.bypassed {
            if !any_on {
                return x;
            }
            // It wasn't kept filled while bypassed.
            self.chorus.clear();
        }
        let x = self.distortion(x, &effects.distortion);
        let x = self.wah(x, &effects.wah);
        let x = self.chorus(x, &effects.chorus);
        let x = self.delay(x, &effects.delay, step_seconds);
        let x = self.reverb(x, &effects.reverb);
        let faded = [self.drive_wet, self.wah_wet, self.chorus_wet, self.delay_in, self.reverb_in];
        self.bypassed = !any_on && faded == [0.0; 5] && self.is_silent();
        x
    }

    /// True once the echoes of the delay and the reverb have died away.
    pub fn is_silent(&self) -> bool {
        self.delay_tail.is_over(self.delay_time + 0.01 * self.sample_rate)
            && self.reverb_tail.is_over(self.reverb_length)
    }

    fn distortion(&mut self, x: f32, d: &Distortion) -> f32 {
        let wet = approach(&mut self.drive_wet, if d.on { d.mix } else { 0.0 }, self.glide);
        if wet == 0.0 {
            return x;
        }
        let shaped = if d.kind == Drive::Bitcrush {
            self.crush(x, d.drive)
        } else {
            let (most, shape): (f32, fn(f32) -> f32) = match d.kind {
                Drive::Overdrive => (30.0, f32::tanh),
                Drive::Crunch => (40.0, |v| v.clamp(-1.0, 1.0)),
                _ => (200.0, fuzz),
            };
            let gain = 1.0 + most * d.drive * d.drive;
            // Scaled so that a typical level of 0.3 comes out about as loud as it went in.
            shape(gain * x) * (0.3 / shape(gain * 0.3))
        };
        // Removes the offset that uneven clipping adds.
        let centered = shaped - self.offset[0] + self.offset_rate * self.offset[1];
        self.offset = [shaped, centered];
        flush(&mut self.offset[1]);
        if d.tone != self.tone_setting {
            self.tone_setting = d.tone;
            // From 400 Hz to 12.8 kHz, evenly in pitch.
            let cutoff = (400.0 * 32f32.powf(d.tone)).min(self.sample_rate * 0.45);
            self.tone_rate = 1.0 - (-TAU * cutoff / self.sample_rate).exp();
        }
        self.tone += (centered - self.tone) * self.tone_rate;
        flush(&mut self.tone);
        x * (1.0 - wet) + self.tone * wet
    }

    /// Holds each sample longer and rounds it to fewer levels, the more drive.
    fn crush(&mut self, x: f32, drive: f32) -> f32 {
        let hold = 1.0 + drive * 15.0 * self.sample_rate / 48000.0;
        self.crush_count += 1.0;
        if self.crush_count >= hold {
            self.crush_count = (self.crush_count - hold).min(hold - 1.0);
            let levels = 2f32.powf(15.0 - 12.0 * drive);
            self.crushed = (x * levels).round() / levels;
        }
        self.crushed
    }

    fn wah(&mut self, x: f32, w: &Wah) -> f32 {
        let wet = approach(&mut self.wah_wet, if w.on { w.mix } else { 0.0 }, self.glide);
        if wet == 0.0 {
            return x;
        }
        let rate = if x.abs() > self.level { self.level_up } else { self.level_down };
        self.level += (x.abs() - self.level) * rate;
        flush(&mut self.level);
        self.wah_phase = (self.wah_phase + w.speed / self.sample_rate).fract();
        // Where the pedal is, from 0 (heel down) to 1 (toe down).
        let pedal = if w.touch {
            (self.level * 4.0).min(1.0)
        } else {
            0.5 - 0.5 * (self.wah_phase * TAU).cos()
        };
        // From 350 Hz to 2.45 kHz, evenly in pitch.
        let cutoff = 350.0 * 7f32.powf(pedal);
        // A resonant band-pass: a state variable filter in the form that stays stable while it
        // sweeps (Zavalishin's "TPT"). Its peak is 1/DAMPING times as loud as the input.
        const DAMPING: f32 = 0.25;
        let g = (PI * cutoff / self.sample_rate).tan();
        let [s1, s2] = self.band;
        let high = (x - (DAMPING + g) * s1 - s2) / (1.0 + g * (g + DAMPING));
        let band = g * high + s1;
        let low = g * band + s2;
        self.band = [band + g * high, low + g * band];
        self.band.iter_mut().for_each(flush);
        // Some of the low end passes too, so that low notes don't vanish while it is open.
        x * (1.0 - wet) + (band + 0.6 * low) * wet
    }

    fn chorus(&mut self, x: f32, c: &Chorus) -> f32 {
        let wet = approach(&mut self.chorus_wet, if c.on { c.mix } else { 0.0 }, self.glide);
        if wet == 0.0 {
            // Kept filled, so that turning it on doesn't bring back old sound.
            self.chorus.push(x);
            return x;
        }
        self.chorus_phase = (self.chorus_phase + 0.8 / self.sample_rate).fract();
        // A copy delayed by 7 to 17 ms, slowly wobbling, sounds like several players at once.
        let ms = 12.0 + 5.0 * c.depth * (self.chorus_phase * TAU).sin();
        let copy = self.chorus.read(ms * 0.001 * self.sample_rate);
        self.chorus.push(x);
        x * (1.0 - wet) + copy * wet
    }

    fn delay(&mut self, x: f32, d: &Delay, step_seconds: f32) -> f32 {
        let input = approach(&mut self.delay_in, if d.on { 1.0 } else { 0.0 }, self.glide);
        let longest = (self.delay.len() - 4) as f32;
        let target = (d.steps as f32 * step_seconds * self.sample_rate).clamp(1.0, longest);
        if self.delay_tail.is_over(self.delay_time + 0.01 * self.sample_rate) {
            // Nothing is echoing, so the time can jump. Sound from before the silence is still
            // stored, and a longer time would reach back to it. Cleared once per silence.
            if self.delay_tail.quiet != u32::MAX {
                self.delay.clear();
                self.delay_tail = Tail::new();
            }
            self.delay_time = target;
            if input == 0.0 || x == 0.0 {
                return x;
            }
        }
        // A change of tempo slides the echoes into place instead of making them jump.
        self.delay_time += (target - self.delay_time) * self.delay_glide;
        let echo = self.delay.read(self.delay_time);
        // Each echo comes back a little darker, as on tape.
        self.echo += (echo - self.echo) * self.echo_rate;
        flush(&mut self.echo);
        self.delay.push(x * input + self.echo * d.feedback);
        self.delay_tail.update(x * input, echo);
        x + echo * d.mix
    }

    fn reverb(&mut self, x: f32, r: &Reverb) -> f32 {
        let input = approach(&mut self.reverb_in, if r.on { 1.0 } else { 0.0 }, self.glide);
        if (input == 0.0 || x == 0.0) && self.reverb_tail.is_over(self.reverb_length) {
            return x;
        }
        let feedback = 0.7 + 0.28 * r.size;
        let send = x * input * 0.015;
        let mut wet: f32 = self.combs.iter_mut().map(|comb| comb.next(send, feedback)).sum();
        for allpass in &mut self.allpasses {
            wet = allpass.next(wet);
        }
        self.reverb_tail.update(x * input, wet);
        x + wet * 3.0 * r.mix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::next_random;

    const SR: f32 = 48000.0;
    /// A step at 120 BPM.
    const STEP: f32 = 0.125;

    fn run(chain: &mut EffectChain, effects: &Effects, input: &[f32]) -> Vec<f32> {
        input.iter().map(|x| chain.process(*x, effects, STEP)).collect()
    }

    fn sine(freq: f32, seconds: f32) -> Vec<f32> {
        let n = (seconds * SR) as usize;
        (0..n).map(|i| 0.3 * (TAU * freq * i as f32 / SR).sin()).collect()
    }

    /// A short burst, then silence.
    fn burst(seconds: f32) -> Vec<f32> {
        let mut input = sine(440.0, seconds);
        input[4800..].fill(0.0);
        input
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
    }

    fn peak(s: &[f32]) -> f32 {
        s.iter().fold(0f32, |m, x| m.max(x.abs()))
    }

    fn crossings(s: &[f32]) -> usize {
        s.windows(2).filter(|w| w[0] * w[1] < 0.0).count()
    }

    /// Each effect alone, then all of them together.
    fn each_effect() -> Vec<(String, Effects)> {
        let off = Effects::default();
        let mut list = Vec::new();
        for (kind, name) in Drive::ALL {
            let mut fx = off;
            (fx.distortion.on, fx.distortion.kind, fx.distortion.drive) = (true, kind, 1.0);
            list.push((name.to_string(), fx));
        }
        for touch in [false, true] {
            let mut fx = off;
            (fx.wah.on, fx.wah.touch) = (true, touch);
            list.push((format!("wah, touch {touch}"), fx));
        }
        let mut fx = off;
        fx.chorus.on = true;
        list.push(("chorus".into(), fx));
        let mut fx = off;
        (fx.delay.on, fx.delay.feedback, fx.delay.mix) = (true, 0.9, 1.0);
        list.push(("delay".into(), fx));
        let mut fx = off;
        (fx.reverb.on, fx.reverb.size, fx.reverb.mix) = (true, 1.0, 1.0);
        list.push(("reverb".into(), fx));
        let mut all = list.iter().fold(off, |all, (_, fx)| Effects {
            distortion: if fx.distortion.on { fx.distortion } else { all.distortion },
            wah: if fx.wah.on { fx.wah } else { all.wah },
            chorus: if fx.chorus.on { fx.chorus } else { all.chorus },
            delay: if fx.delay.on { fx.delay } else { all.delay },
            reverb: if fx.reverb.on { fx.reverb } else { all.reverb },
        });
        all.distortion.kind = Drive::Fuzz;
        list.push(("all".into(), all));
        list
    }

    #[test]
    fn with_every_effect_off_the_sound_is_unchanged() {
        let input = sine(220.0, 0.5);
        let mut chain = EffectChain::new(SR);
        assert_eq!(run(&mut chain, &Effects::default(), &input), input);
        assert!(chain.is_silent());
    }

    #[test]
    fn every_effect_keeps_a_sensible_level() {
        let input = sine(220.0, 2.0);
        let dry = rms(&input);
        for (name, fx) in each_effect() {
            let out = run(&mut EffectChain::new(SR), &fx, &input);
            assert!(out.iter().all(|s| s.is_finite()), "{name}");
            let level = rms(&out[SR as usize / 2..]) / dry;
            println!("{name:20} level {level:.2}, peak {:.2}", peak(&out));
            assert!((0.5..3.0).contains(&level), "{name}: {level}");
            assert!(peak(&out) < 4.0, "{name}");
        }
    }

    #[test]
    fn every_effect_goes_silent_after_the_sound_stops() {
        for (name, fx) in each_effect() {
            let mut chain = EffectChain::new(SR);
            run(&mut chain, &fx, &burst(1.0));
            let silence = vec![0.0; 60 * SR as usize];
            let out = run(&mut chain, &fx, &silence);
            let end = out.iter().rposition(|s| s.abs() > 1e-4).unwrap_or(0) as f32 / SR;
            println!("{name:20} rings for {end:.1} s");
            assert!(chain.is_silent(), "{name}");
            assert!(out[out.len() - 100..].iter().all(|s| *s == 0.0), "{name}");
        }
    }

    #[test]
    fn echoes_come_in_time() {
        let mut fx = Effects::default();
        (fx.delay.on, fx.delay.steps, fx.delay.mix) = (true, 4, 1.0); // a quarter note: 0.5 s
        let out = run(&mut EffectChain::new(SR), &fx, &burst(1.6));
        let echo = 24000;
        assert!(peak(&out[6000..echo - 10]) < 1e-6, "silent until the echo");
        assert!(peak(&out[echo..echo + 4800]) > 0.1);
        assert!(peak(&out[2 * echo..2 * echo + 4800]) > 0.03, "and again, softer");
    }

    #[test]
    fn a_tail_rings_out_after_its_effect_is_turned_off() {
        for delay in [false, true] {
            let mut fx = Effects::default();
            (fx.delay.on, fx.delay.steps, fx.delay.feedback) = (delay, 2, 0.6);
            fx.reverb.on = !delay;
            let mut chain = EffectChain::new(SR);
            run(&mut chain, &fx, &burst(0.15));
            (fx.delay.on, fx.reverb.on) = (false, false);
            let out = run(&mut chain, &fx, &vec![0.0; 24000]);
            assert!(peak(&out) > 0.01, "delay {delay}");
            // New sound no longer goes in.
            let mut chain = EffectChain::new(SR);
            let out = run(&mut chain, &fx, &burst(1.0));
            assert!(peak(&out[6000..]) < 1e-6, "delay {delay}");
        }
    }

    #[test]
    fn a_longer_delay_does_not_bring_back_old_sound() {
        for off_between in [false, true] {
            let mut fx = Effects::default();
            (fx.delay.on, fx.delay.steps, fx.delay.feedback) = (true, 1, 0.0);
            let mut chain = EffectChain::new(SR);
            run(&mut chain, &fx, &burst(1.0));
            assert!(chain.is_silent());
            if off_between {
                fx.delay.on = false;
                run(&mut chain, &fx, &vec![0.0; 24000]);
                assert!(chain.bypassed);
                fx.delay.on = true;
            }
            fx.delay.steps = 8;
            let out = run(&mut chain, &fx, &vec![1e-4; 96000]);
            assert!(peak(&out) < 1e-3, "off between {off_between}: {}", peak(&out));
        }
    }

    #[test]
    fn distortion_squares_off_a_sine() {
        let input = sine(220.0, 0.5);
        for kind in [Drive::Overdrive, Drive::Crunch, Drive::Fuzz] {
            let mut fx = Effects::default();
            (fx.distortion.on, fx.distortion.kind) = (true, kind);
            (fx.distortion.drive, fx.distortion.tone) = (1.0, 1.0);
            let out = &run(&mut EffectChain::new(SR), &fx, &input)[4800..];
            // A sine's peak is 1.41 times its average level; a square's, 1.
            let crest = peak(out) / rms(out);
            assert!(crest < 1.25, "{kind:?}: {crest}");
        }
    }

    #[test]
    fn the_bitcrusher_uses_few_levels() {
        let mut fx = Effects::default();
        (fx.distortion.on, fx.distortion.kind, fx.distortion.drive) = (true, Drive::Bitcrush, 1.0);
        let mut chain = EffectChain::new(SR);
        let mut steps = 0;
        let mut last = 0.0;
        for x in sine(220.0, 0.5) {
            chain.crush(x, 1.0);
            if chain.crushed != last {
                steps += 1;
                last = chain.crushed;
                assert_eq!((last * 8.0).fract(), 0.0, "{last}");
            }
        }
        assert!(steps < SR as usize / 2 / 16, "{steps}");
        assert!(run(&mut chain, &fx, &sine(220.0, 0.1)).iter().all(|s| s.is_finite()));
    }

    #[test]
    fn the_wah_sweeps() {
        let mut random = 1;
        let noise: Vec<f32> = (0..SR as usize)
            .map(|_| next_random(&mut random) as f32 / u32::MAX as f32 * 0.6 - 0.3)
            .collect();
        let mut fx = Effects::default();
        (fx.wah.on, fx.wah.speed) = (true, 2.0);
        let out = run(&mut EffectChain::new(SR), &fx, &noise);
        // Brightness, as the number of zero crossings, in every 20 ms.
        let bright: Vec<_> = out.chunks(960).map(crossings).collect();
        let (low, high) = (bright.iter().min().unwrap(), bright.iter().max().unwrap());
        assert!(*high as f32 > 3.0 * *low as f32, "{low} {high}");

        // The touch wah opens up when played louder.
        fx.wah.touch = true;
        let mut chain = EffectChain::new(SR);
        let quiet: Vec<f32> = noise.iter().map(|x| x * 0.1).collect();
        let soft = crossings(&run(&mut chain, &fx, &quiet)[9600..]);
        let loud = crossings(&run(&mut chain, &fx, &noise)[9600..]);
        assert!(loud as f32 > 2.0 * soft as f32, "{soft} {loud}");
    }
}
