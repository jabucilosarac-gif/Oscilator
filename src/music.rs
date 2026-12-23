//! Music theory: notes, scales and rhythms.

pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

pub struct Scale {
    pub name: &'static str,
    /// Semitones above the root, ascending, starting at 0.
    pub semitones: &'static [i32],
}

pub const SCALES: [Scale; 7] = [
    Scale { name: "Minor pentatonic", semitones: &[0, 3, 5, 7, 10] },
    Scale { name: "Major pentatonic", semitones: &[0, 2, 4, 7, 9] },
    Scale { name: "Minor", semitones: &[0, 2, 3, 5, 7, 8, 10] },
    Scale { name: "Major", semitones: &[0, 2, 4, 5, 7, 9, 11] },
    Scale { name: "Harmonic minor", semitones: &[0, 2, 3, 5, 7, 8, 11] },
    Scale { name: "Blues", semitones: &[0, 3, 5, 6, 7, 10] },
    Scale { name: "Chromatic", semitones: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] },
];

impl Scale {
    /// Semitones above the root for any degree, including negative ones and other octaves.
    pub fn offset(&self, degree: i32) -> i32 {
        let n = self.semitones.len() as i32;
        12 * degree.div_euclid(n) + self.semitones[degree.rem_euclid(n) as usize]
    }

    /// The scale degree closest to the given MIDI note.
    pub fn nearest_degree(&self, root: i32, midi: f32) -> i32 {
        let n = self.semitones.len() as i32;
        let octave = ((midi - root as f32) / 12.0).floor() as i32;
        let distance = |d: i32| ((root + self.offset(d)) as f32 - midi).abs();
        (octave * n..=(octave + 1) * n)
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
            .unwrap_or(0)
    }

    pub fn contains(&self, root: i32, midi: i32) -> bool {
        self.semitones.contains(&(midi - root).rem_euclid(12))
    }
}

pub fn freq_to_midi(freq: f32) -> f32 {
    69.0 + 12.0 * (freq / 440.0).log2()
}

pub fn midi_to_freq(midi: f32) -> f32 {
    440.0 * 2f32.powf((midi - 69.0) / 12.0)
}

/// Name of the closest note, e.g. "A4".
pub fn note_name(freq: f32) -> String {
    let midi = freq_to_midi(freq).round() as i32;
    format!("{}{}", NOTE_NAMES[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
}

/// Xorshift random numbers; plenty for noise and random melodies. `state` must not be 0.
pub fn next_random(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

/// Whether step `i` of `steps` is a hit, when `hits` are spread as evenly as possible
/// (a Euclidean rhythm). The first is always on step 0.
pub fn euclid(hits: usize, steps: usize, i: usize) -> bool {
    (i * hits) % steps < hits
}
