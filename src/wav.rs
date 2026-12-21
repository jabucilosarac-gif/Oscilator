//! Exports a song as a 16-bit mono WAV file.

use crate::engine::{CHANNELS, Engine, STEPS, Song};
use std::path::Path;

const SAMPLE_RATE: u32 = 48000;

/// Exports only the channels marked in `channels`, whether or not they are on in the song.
pub fn export(
    path: &Path,
    mut song: Song,
    channels: [bool; CHANNELS],
    bars: u32,
) -> std::io::Result<()> {
    for (channel, selected) in song.channels.iter_mut().zip(channels) {
        channel.on = selected;
        channel.solo = false;
    }
    std::fs::write(path, encode(&render(song, bars)))
}

/// Renders `bars` bars from the start, then lets the last notes ring out.
fn render(mut song: Song, bars: u32) -> Vec<f32> {
    song.playing = true;
    let step_seconds = 60.0 / (song.bpm as f64 * 4.0);
    let length = (bars as f64 * STEPS as f64 * step_seconds * SAMPLE_RATE as f64).round() as usize;
    let mut engine = Engine::new(SAMPLE_RATE as f32, song);
    let mut samples: Vec<f32> = (0..length).map(|_| engine.next_sample()).collect();
    song.playing = false;
    engine.set_song(song);
    while !engine.is_silent() {
        samples.push(engine.next_sample());
    }
    samples
}

fn encode(samples: &[f32]) -> Vec<u8> {
    let data_len = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend(b"RIFF");
    out.extend((36 + data_len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(SAMPLE_RATE.to_le_bytes());
    out.extend((SAMPLE_RATE * 2).to_le_bytes()); // bytes per second
    out.extend(2u16.to_le_bytes()); // bytes per frame
    out.extend(16u16.to_le_bytes()); // bits per sample
    out.extend(b"data");
    out.extend(data_len.to_le_bytes());
    for s in samples {
        out.extend(((s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_has_requested_bars_and_fades_to_silence() {
        let song = Song { bpm: 120.0, ..Song::default() };
        let samples = render(song, 2);
        // 2 bars at 120 BPM = 4 s, plus the ring-out.
        assert!(samples.len() > 4 * 48000 && samples.len() < 9 * 48000);
        assert!(samples.iter().any(|s| s.abs() > 0.1));
        assert!(samples.last().unwrap().abs() < 0.001);
    }

    #[test]
    fn header_matches_data() {
        let wav = encode(&[0.0, 1.0, -1.0]);
        assert_eq!(wav.len(), 50);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav[4..8], 42u32.to_le_bytes());
        assert_eq!(wav[40..44], 6u32.to_le_bytes());
        assert_eq!(wav[46..48], 32767i16.to_le_bytes());
        assert_eq!(wav[48..50], (-32767i16).to_le_bytes());
    }

    #[test]
    fn export_contains_only_the_selected_channels() {
        let path = std::env::temp_dir().join(format!("oscilator_{}.wav", std::process::id()));
        let mut song = Song::default();
        song.channels[0].solo = true; // must not silence the selected channel
        let save = |song: Song, selected: &[usize]| {
            let channels = std::array::from_fn(|i| selected.contains(&i));
            export(&path, song, channels, 1).unwrap();
            std::fs::read(&path).unwrap()
        };
        let trumpet = save(song, &[2]); // off in the song, but selected
        let both = save(song, &[0, 2]);
        song.channels[2].on = true;
        song.channels[0].on = false;
        song.channels[1].on = false;
        let expected = encode(&render(song, 1));
        let nothing = save(song, &[]);
        std::fs::remove_file(&path).unwrap();
        assert!(trumpet == expected);
        assert!(both != trumpet);
        assert!(nothing[44..].iter().all(|b| *b == 0));
    }
}
