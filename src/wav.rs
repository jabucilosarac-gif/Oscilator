//! Writes 16-bit mono WAV files, and renders songs for them.

use crate::engine::{Engine, MAX_CHANNELS, STEPS, Song};
use std::path::Path;

const SAMPLE_RATE: u32 = 48000;
/// Strong echoes can go on for half a minute, so the end rings out for at most this long.
const RING_OUT_SECONDS: u32 = 10;

/// A long sequence could otherwise fill the memory.
const LONGEST_SECONDS: f64 = 3600.0;

/// How long `bars` bars take, or the whole sequence played once, if it is on.
fn seconds(song: &Song, bars: u32) -> f64 {
    let sequence = song.sequence.is_active();
    let steps = if sequence { song.sequence_steps() } else { bars as usize * STEPS };
    steps as f64 * 60.0 / (song.bpm as f64 * 4.0)
}

/// Exports only the channels marked in `channels`, whether or not they are on in the song.
/// The keyboard is left out: it is only played live.
pub fn export(
    path: &Path,
    mut song: Song,
    channels: [bool; MAX_CHANNELS],
    bars: u32,
) -> std::io::Result<()> {
    for (ch, channel) in song.channels.iter_mut().enumerate() {
        channel.on = channels[ch] && ch < song.count;
        channel.solo = false;
    }
    if seconds(&song, bars) > LONGEST_SECONDS {
        return Err(std::io::Error::other("the sequence is longer than an hour"));
    }
    std::fs::write(path, encode(&render(song, bars), SAMPLE_RATE)?)
}

/// Renders `bars` bars, or the sequence, from the start, then lets the last notes and echoes
/// ring out.
fn render(mut song: Song, bars: u32) -> Vec<i16> {
    song.playing = true;
    song.keyboard.held = 0;
    song.sequence.repeat = false;
    let length = (seconds(&song, bars) * SAMPLE_RATE as f64).round() as usize;
    let mut engine = Engine::new(SAMPLE_RATE as f32, song);
    let mut samples: Vec<i16> = (0..length).map(|_| to_i16(engine.next_sample())).collect();
    song.playing = false;
    engine.set_song(song);
    let most = samples.len() + (RING_OUT_SECONDS * SAMPLE_RATE) as usize;
    while !engine.is_silent() && samples.len() < most {
        samples.push(to_i16(engine.next_sample()));
    }
    if samples.len() == most {
        // Cut short, so the last second fades out.
        let fade = SAMPLE_RATE as usize;
        for (i, sample) in samples[most - fade..].iter_mut().enumerate() {
            *sample = (*sample as f32 * (1.0 - i as f32 / fade as f32)).round() as i16;
        }
    }
    samples
}

pub fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

/// The size of the sound in bytes. A WAV file stores its size, with the rest of the header, in
/// 32 bits, which is enough for about 12 hours at 48 kHz.
fn data_len(samples: usize) -> std::io::Result<u32> {
    let bytes = samples as u64 * 2;
    if bytes + 36 > u32::MAX as u64 {
        return Err(std::io::Error::other("too long for a WAV file (the limit is 4 GB)"));
    }
    Ok(bytes as u32)
}

pub fn encode(samples: &[i16], sample_rate: u32) -> std::io::Result<Vec<u8>> {
    let data_len = data_len(samples.len())?;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend(b"RIFF");
    out.extend((36 + data_len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(sample_rate.to_le_bytes());
    out.extend((sample_rate * 2).to_le_bytes()); // bytes per second
    out.extend(2u16.to_le_bytes()); // bytes per frame
    out.extend(16u16.to_le_bytes()); // bits per sample
    out.extend(b"data");
    out.extend(data_len.to_le_bytes());
    for s in samples {
        out.extend(s.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Part;

    #[test]
    fn export_has_requested_bars_and_fades_to_silence() {
        let song = Song { bpm: 120.0, ..Song::default() };
        let samples = render(song, 2);
        // 2 bars at 120 BPM = 4 s, plus the ring-out.
        assert!(samples.len() > 4 * 48000 && samples.len() < 9 * 48000);
        assert!(samples.iter().any(|s| s.abs() > 3000));
        assert!(samples.last().unwrap().abs() < 30);
    }

    #[test]
    fn echoes_ring_out_but_not_forever() {
        let mut song = Song { bpm: 120.0, ..Song::default() };
        let plain = render(song, 1).len();
        song.channels[0].effects.reverb.on = true;
        let reverb = render(song, 1).len();
        assert!(reverb > plain + 24000, "{plain} {reverb}");
        let delay = &mut song.channels[1].effects.delay;
        (delay.on, delay.feedback, delay.mix) = (true, 0.9, 1.0);
        let samples = render(song, 1);
        let most = (2 + RING_OUT_SECONDS) as usize * 48000;
        assert_eq!(samples.len(), most);
        assert_eq!(*samples.last().unwrap(), 0, "fades out");
    }

    #[test]
    fn a_sequence_is_exported_whole() {
        let mut song = Song { bpm: 120.0, ..Song::default() };
        song.sequence.on = true;
        song.sequence.add(Part { channels: 0b01, repeats: 2 });
        song.sequence.add(Part { channels: 0b10, repeats: 1 });
        let length = render(song, 1).len(); // 3 bars of 2 s, whatever the number of bars
        assert!((6 * 48000..11 * 48000).contains(&length), "{length}");
        song.sequence.parts[0].repeats = 5000;
        assert!(export(Path::new("unused.wav"), song, [true; MAX_CHANNELS], 1).is_err());
    }

    #[test]
    fn header_matches_data() {
        let wav = encode(&[0.0, 1.0, -1.0].map(to_i16), 44100).unwrap();
        assert_eq!(wav.len(), 50);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav[4..8], 42u32.to_le_bytes());
        assert_eq!(wav[24..28], 44100u32.to_le_bytes());
        assert_eq!(wav[40..44], 6u32.to_le_bytes());
        assert_eq!(wav[46..48], 32767i16.to_le_bytes());
        assert_eq!(wav[48..50], (-32767i16).to_le_bytes());
    }

    #[test]
    fn a_file_over_4_gb_is_refused() {
        let most = (u32::MAX as usize - 36) / 2;
        assert_eq!(data_len(most).unwrap(), u32::MAX - 37);
        assert!(data_len(most + 1).is_err());
    }

    #[test]
    fn export_contains_only_the_selected_channels() {
        let path = std::env::temp_dir().join(format!("oscilator_{}.wav", std::process::id()));
        let mut song = Song::default();
        song.add_channel();
        song.channels[2].steps[2].on = true;
        song.channels[2].on = false;
        song.keyboard.held = 1; // must not end up in the file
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
        song.keyboard.held = 0;
        let expected = encode(&render(song, 1), SAMPLE_RATE).unwrap();
        let nothing = save(song, &[]);
        std::fs::remove_file(&path).unwrap();
        assert!(trumpet == expected);
        assert!(both != trumpet);
        assert!(nothing[44..].iter().all(|b| *b == 0));
    }
}
