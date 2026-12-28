//! Local microphone vocal pitch detector and live stability scorer for Sing Karaoke Studio.
//!
//! Runs 100% locally (no cloud, no recording saved). Uses `cpal` on Windows/macOS to read
//! short mono buffers from the default input device, estimates fundamental frequency via
//! normalized autocorrelation (YIN-style CMNDF), maps it to MIDI note + cents deviation,
//! and tracks a rolling pitch ribbon + on-pitch stability score.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const HISTORY_LEN: usize = 96;
const MIN_HZ: f32 = 80.0;
const MAX_HZ: f32 = 1000.0;
const RMS_GATE: f32 = 0.015;
const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

#[derive(Clone, Debug)]
pub struct Sample {
    pub hz: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub running: bool,
    pub error: Option<String>,
    pub current: Option<Sample>,
    pub score: u8,
    pub voiced_frames: u64,
    pub history: Vec<Option<f32>>, // MIDI notes (None = silence/unvoiced)
}

struct Inner {
    current: Option<Sample>,
    rms: f32,
    voiced_frames: u64,
    on_pitch_frames: u64,
    history: VecDeque<Option<f32>>,
    error: Option<String>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            current: None,
            rms: 0.0,
            voiced_frames: 0,
            on_pitch_frames: 0,
            history: VecDeque::with_capacity(HISTORY_LEN),
            error: None,
        }
    }
}

pub struct Monitor {
    stop: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    inner: Arc<Mutex<Inner>>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn start(&self) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stop.store(false, Ordering::Relaxed);
        *self.inner.lock().unwrap() = Inner::default();

        let stop = self.stop.clone();
        let running = self.running.clone();
        let inner = self.inner.clone();
        let res = std::thread::Builder::new().name("sing-mic".into()).spawn(move || {
            if let Err(err) = capture_loop(&stop, &inner) {
                log::warn!("sing mic: {err}");
                inner.lock().unwrap().error = Some(err);
            }
            running.store(false, Ordering::SeqCst);
        });
        if res.is_err() {
            self.running.store(false, Ordering::SeqCst);
            self.inner.lock().unwrap().error = Some("Could not start microphone thread".to_owned());
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn reset_score(&self) {
        let mut s = self.inner.lock().unwrap();
        s.voiced_frames = 0;
        s.on_pitch_frames = 0;
        s.history.clear();
    }

    pub fn snapshot(&self) -> Snapshot {
        let s = self.inner.lock().unwrap();
        let score = if s.voiced_frames == 0 {
            0
        } else {
            ((s.on_pitch_frames as f32 / s.voiced_frames as f32) * 100.0).round().clamp(0.0, 100.0) as u8
        };
        Snapshot {
            running: self.is_running(),
            error: s.error.clone(),
            current: s.current.clone(),
            score,
            voiced_frames: s.voiced_frames,
            history: s.history.iter().copied().collect(),
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Maps a frequency in Hz to `(midi_float, note_name, cents_deviation)`.
pub fn hz_to_note(hz: f32) -> (f32, String, f32) {
    let midi = 69.0 + 12.0 * (hz / 440.0).log2();
    let nearest = midi.round() as i32;
    let cents = (midi - nearest as f32) * 100.0;
    let idx = nearest.rem_euclid(12) as usize;
    let octave = nearest.div_euclid(12) - 1;
    (midi, format!("{}{octave}", NOTE_NAMES[idx]), cents)
}

/// Computes the RMS amplitude of `buf`.
fn rms_of(buf: &[f32]) -> f32 {
    if buf.is_empty() {
        return 0.0;
    }
    (buf.iter().map(|v| v * v).sum::<f32>() / buf.len() as f32).sqrt()
}

/// YIN-style cumulative mean normalized difference pitch detector.
/// Returns `Some(hz)` for clear voiced audio between `MIN_HZ` and `MAX_HZ`.
pub fn detect_pitch(buf: &[f32], sample_rate: u32) -> Option<f32> {
    if buf.len() < 512 || sample_rate < 8_000 {
        return None;
    }
    if rms_of(buf) < RMS_GATE {
        return None;
    }
    let min_lag = (sample_rate as f32 / MAX_HZ).floor() as usize;
    let max_lag = ((sample_rate as f32 / MIN_HZ).ceil() as usize).min(buf.len() / 2);
    if min_lag >= max_lag {
        return None;
    }
    let win = buf.len() - max_lag;
    let mut cmndf = vec![0f32; max_lag + 1];
    cmndf[0] = 1.0;
    let mut running_sum = 0.0f32;

    for tau in 1..=max_lag {
        let mut diff = 0.0f32;
        for i in 0..win {
            let d = buf[i] - buf[i + tau];
            diff += d * d;
        }
        running_sum += diff;
        cmndf[tau] = if running_sum > 1e-12 { diff * tau as f32 / running_sum } else { 1.0 };
    }

    // First local minimum below threshold yields the fundamental period cleanly.
    const THRESHOLD: f32 = 0.16;
    let mut tau = min_lag;
    while tau < max_lag {
        if cmndf[tau] < THRESHOLD {
            while tau + 1 < max_lag && cmndf[tau + 1] < cmndf[tau] {
                tau += 1;
            }
            // Parabolic interpolation for sub-sample frequency precision.
            let better = if tau > min_lag && tau < max_lag {
                let (s0, s1, s2) = (cmndf[tau - 1], cmndf[tau], cmndf[tau + 1]);
                let denom = s0 - 2.0 * s1 + s2;
                if denom.abs() > 1e-6 {
                    tau as f32 + 0.5 * (s0 - s2) / denom
                } else {
                    tau as f32
                }
            } else {
                tau as f32
            };
            let hz = sample_rate as f32 / better;
            return (MIN_HZ..=MAX_HZ).contains(&hz).then_some(hz);
        }
        tau += 1;
    }
    None
}

fn push_frame(inner: &Mutex<Inner>, rms: f32, hz: Option<f32>) {
    let mut s = inner.lock().unwrap();
    s.rms = rms;
    match hz {
        Some(hz) => {
            let (midi, _, cents) = hz_to_note(hz);
            s.current = Some(Sample { hz });
            s.voiced_frames += 1;
            if cents.abs() <= 25.0 {
                s.on_pitch_frames += 1;
            }
            s.history.push_back(Some(midi));
        }
        None => {
            s.current = None;
            s.history.push_back(None);
        }
    }
    while s.history.len() > HISTORY_LEN {
        s.history.pop_front();
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn capture_loop(stop: &AtomicBool, inner: &Arc<Mutex<Inner>>) -> Result<(), String> {
    use cpal::{FromSample, SampleFormat, SizedSample};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let device = cpal::default_host().default_input_device().ok_or_else(|| "No microphone found".to_owned())?;
    let config = device.default_input_config().map_err(|e| format!("Microphone error: {e}"))?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    let win_len = ((rate as usize) / 20).clamp(1024, 4096); // ~50 ms window
    let hop_len = (win_len / 2).max(512);
    // Bounded channel keeps the real-time cpal audio callback completely free of heavy DSP.
    let (tx, rx) = crossbeam_channel::bounded::<Vec<f32>>(16);

    fn build<T: SizedSample>(
        device: &cpal::Device,
        cfg: cpal::StreamConfig,
        channels: usize,
        tx: crossbeam_channel::Sender<Vec<f32>>,
    ) -> Result<cpal::Stream, cpal::Error>
    where
        f32: FromSample<T>,
    {
        let ch = channels.max(1);
        let audio = move |data: &[T], _: &_| {
            let mut mono = Vec::with_capacity(data.len() / ch + 1);
            for frame in data.chunks(ch) {
                let mut sum = 0.0f32;
                for s in frame {
                    sum += f32::from_sample_(*s);
                }
                mono.push(sum / frame.len().max(1) as f32);
            }
            let _ = tx.try_send(mono);
        };
        let err = move |e: cpal::Error| {
            use cpal::ErrorKind::Xrun;
            if e.kind() != Xrun {
                log::warn!("sing mic stream: {e}");
            }
        };
        device.build_input_stream(cfg, audio, err, None)
    }

    let c = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, c, channels, tx),
        SampleFormat::I16 => build::<i16>(&device, c, channels, tx),
        SampleFormat::I32 => build::<i32>(&device, c, channels, tx),
        f => return Err(format!("Unsupported microphone format: {f}")),
    }
    .map_err(|e| format!("Could not open microphone: {e}"))?;
    stream.play().map_err(|e| format!("Could not start microphone: {e}"))?;

    let mut ring = Vec::<f32>::with_capacity(win_len * 2);
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(std::time::Duration::from_millis(40)) {
            Ok(chunk) => {
                ring.extend_from_slice(&chunk);
                // Keep latency low if the thread ever falls behind.
                if ring.len() > win_len * 4 {
                    let drop_n = ring.len() - win_len * 2;
                    ring.drain(..drop_n);
                }
                while ring.len() >= win_len {
                    let slice = &ring[..win_len];
                    let rms = rms_of(slice);
                    let hz = detect_pitch(slice, rate);
                    push_frame(inner, rms, hz);
                    ring.drain(..hop_len.min(ring.len()));
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn capture_loop(_stop: &AtomicBool, _inner: &Arc<Mutex<Inner>>) -> Result<(), String> {
    Err("Microphone pitch guide is not available on this platform yet".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pure_sine_pitches_accurately() {
        let rate = 48_000u32;
        for target_hz in [220.0f32, 329.63, 440.0, 523.25] {
            let buf: Vec<f32> = (0..2048).map(|i| 0.4 * (2.0 * std::f32::consts::PI * target_hz * i as f32 / rate as f32).sin()).collect();
            let got = detect_pitch(&buf, rate).expect("should detect pitch");
            let err_hz = (got - target_hz).abs();
            assert!(err_hz < 2.5, "expected {target_hz} Hz, got {got} Hz");
        }
    }

    #[test]
    fn silence_returns_none_and_note_mapping_matches() {
        assert!(detect_pitch(&vec![0.0; 2048], 48_000).is_none());
        let (midi, name, cents) = hz_to_note(440.0);
        assert!((midi - 69.0).abs() < 0.01);
        assert_eq!(name, "A4");
        assert!(cents.abs() < 0.5);
    }
}
