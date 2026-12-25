//! Records everything the sound card plays.

use crate::wav;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often recorded samples are collected.
const INTERVAL: Duration = Duration::from_millis(20);

/// Hands samples from the audio thread to the recorder without locks or allocations.
pub struct Tap {
    /// 0 while there is no sound card.
    pub sample_rate: AtomicU32,
    on: AtomicBool,
    /// A ring buffer of `f32` bits. It holds several seconds and is emptied every `INTERVAL`.
    ring: Box<[AtomicU32]>,
    written: AtomicUsize,
    read: AtomicUsize,
}

impl Tap {
    const LEN: usize = 1 << 19;

    pub fn new() -> Self {
        Tap {
            sample_rate: AtomicU32::new(0),
            on: AtomicBool::new(false),
            ring: (0..Self::LEN).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
        }
    }

    /// Called by the audio thread for every sample.
    pub fn push(&self, sample: f32) {
        if !self.on.load(Ordering::Relaxed) {
            return;
        }
        let written = self.written.load(Ordering::Relaxed);
        if written.wrapping_sub(self.read.load(Ordering::Acquire)) < Self::LEN {
            self.ring[written % Self::LEN].store(sample.to_bits(), Ordering::Relaxed);
            self.written.store(written.wrapping_add(1), Ordering::Release);
        }
    }

    fn collect(&self, samples: &mut Vec<i16>) {
        let written = self.written.load(Ordering::Acquire);
        let mut read = self.read.load(Ordering::Relaxed);
        while read != written {
            let bits = self.ring[read % Self::LEN].load(Ordering::Relaxed);
            samples.push(wav::to_i16(f32::from_bits(bits)));
            read = read.wrapping_add(1);
        }
        self.read.store(read, Ordering::Release);
    }
}

/// A recording in progress.
pub struct Recorder {
    tap: Arc<Tap>,
    thread: JoinHandle<Vec<i16>>,
    start: Instant,
}

impl Recorder {
    pub fn start(tap: Arc<Tap>) -> Self {
        // Skip anything left over from the previous recording.
        tap.read.store(tap.written.load(Ordering::Acquire), Ordering::Release);
        tap.on.store(true, Ordering::Relaxed);
        // A thread of its own keeps collecting even while the window is minimized.
        let source = tap.clone();
        let thread = std::thread::spawn(move || {
            let mut samples = Vec::new();
            loop {
                let last = !source.on.load(Ordering::Relaxed);
                std::thread::sleep(INTERVAL);
                source.collect(&mut samples);
                if last {
                    return samples;
                }
            }
        });
        Recorder { tap, thread, start: Instant::now() }
    }

    pub fn seconds(&self) -> u64 {
        self.start.elapsed().as_secs()
    }

    pub fn stop(self) -> Take {
        self.tap.on.store(false, Ordering::Relaxed);
        Take {
            samples: self.thread.join().unwrap_or_default(),
            sample_rate: self.tap.sample_rate.load(Ordering::Relaxed),
            saved: AtomicBool::new(false),
        }
    }
}

/// A finished recording.
pub struct Take {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
    pub saved: AtomicBool,
}

impl Take {
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, wav::encode(&self.samples, self.sample_rate)?)?;
        self.saved.store(true, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_every_sample_between_start_and_stop() {
        let tap = Arc::new(Tap::new());
        tap.sample_rate.store(44100, Ordering::Relaxed);
        for _ in 0..2 {
            tap.push(1.0); // before the start, so not recorded
            let recorder = Recorder::start(tap.clone());
            // More than fits into the ring, so it has to be emptied along the way.
            let total = Tap::LEN + Tap::LEN / 2;
            for i in 0..total {
                if i % 50000 == 0 {
                    std::thread::sleep(INTERVAL);
                }
                tap.push((i % 1000) as f32 / 1000.0);
            }
            let take = recorder.stop();
            tap.push(1.0);
            assert_eq!((take.samples.len(), take.sample_rate), (total, 44100));
            let expected = |i: usize| wav::to_i16((i % 1000) as f32 / 1000.0);
            assert!(take.samples.iter().enumerate().all(|(i, s)| *s == expected(i)));
        }
    }
}
