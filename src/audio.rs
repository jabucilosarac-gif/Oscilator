//! Connection to the sound card.

use crate::engine::{Engine, Song};
use crate::record::Tap;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Shared between the GUI and the audio thread.
pub struct Shared {
    pub song: Mutex<Song>,
    /// See `Engine::current_step`, `current_part` and `is_finished`.
    pub step: AtomicUsize,
    pub part: AtomicUsize,
    pub finished: AtomicBool,
    pub tap: Arc<Tap>,
    pub error: Mutex<Option<String>>,
}

impl Shared {
    pub fn new(song: Song) -> Self {
        Shared {
            song: Mutex::new(song),
            step: AtomicUsize::new(0),
            part: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            tap: Arc::new(Tap::new()),
            error: Mutex::new(None),
        }
    }
}

/// Starts audio on the default output. It runs for as long as the returned `Stream` exists.
pub fn start(shared: Arc<Shared>) -> Result<Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No audio output device found")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config: StreamConfig = config.into();
    match format {
        SampleFormat::F32 => build::<f32>(&device, config, shared),
        SampleFormat::F64 => build::<f64>(&device, config, shared),
        SampleFormat::I16 => build::<i16>(&device, config, shared),
        SampleFormat::I24 => build::<cpal::I24>(&device, config, shared),
        SampleFormat::I32 => build::<i32>(&device, config, shared),
        SampleFormat::U8 => build::<u8>(&device, config, shared),
        SampleFormat::U16 => build::<u16>(&device, config, shared),
        other => Err(format!("Unsupported audio format: {other}")),
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    shared: Arc<Shared>,
) -> Result<Stream, String> {
    let channels = config.channels as usize;
    let song = *shared.song.lock().unwrap();
    let mut engine = Engine::new(config.sample_rate as f32, song);
    shared.tap.sample_rate.store(config.sample_rate, Ordering::Relaxed);
    let errors = shared.clone();

    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                // Never wait for the GUI: if it is busy, the change arrives in the next block.
                let song = shared.song.try_lock().ok().map(|song| *song);
                if let Some(song) = song {
                    engine.set_song(song);
                }
                for frame in data.chunks_mut(channels) {
                    let sample = engine.next_sample();
                    shared.tap.push(sample);
                    frame.fill(T::from_sample(sample));
                }
                shared.step.store(engine.current_step(), Ordering::Relaxed);
                shared.part.store(engine.current_part(), Ordering::Relaxed);
                shared.finished.store(engine.is_finished(), Ordering::Relaxed);
            },
            move |err: cpal::Error| match err.kind() {
                // These are warnings; audio keeps running.
                ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {
                    eprintln!("{err}")
                }
                _ => *errors.error.lock().unwrap() = Some(err.to_string()),
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Recorder;
    use std::time::Duration;

    /// Plays and records one second on the real sound card:
    /// `cargo test sound_card -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sound_card_is_recorded() {
        let song = Song { playing: true, master: 0.1, ..Song::default() };
        let shared = Arc::new(Shared::new(song));
        let _stream = start(shared.clone()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let recorder = Recorder::start(shared.tap.clone());
        std::thread::sleep(Duration::from_secs(1));
        let take = recorder.stop();
        let seconds = take.samples.len() as f32 / take.sample_rate as f32;
        println!("{seconds:.2} s at {} Hz", take.sample_rate);
        assert!((0.8..1.2).contains(&seconds));
        assert!(take.samples.iter().any(|s| s.abs() > 300));
    }
}
