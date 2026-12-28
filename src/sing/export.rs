//! Offline instrumental WAV export for Sing Studio.
//!
//! Decodes a track's audio from `downloads::open` or `audio_cache::open`, runs it through
//! the existing local Sing MDX-Net worker (`crate::sing::separate`), applies the current
//! dual-stem levels (`voc_level`, `inst_level`), and writes a standard 16-bit PCM `.wav`
//! file with live progress and cancellation support.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, bail};
use rodio::Source;

use crate::stream::Shared;

#[derive(Clone, Debug)]
pub enum Status {
    Idle,
    Running { progress: f32 },
    Done { path: PathBuf, title: String },
    Failed(String),
}

static STATE: Mutex<Status> = Mutex::new(Status::Idle);
static CANCEL: AtomicBool = AtomicBool::new(false);
static PROGRESS: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

pub fn progress() -> f32 {
    f32::from_bits(PROGRESS.load(Ordering::Relaxed)).clamp(0.0, 1.0)
}

pub fn status() -> Status {
    let mut s = STATE.lock().unwrap().clone();
    if let Status::Running { ref mut progress, .. } = s {
        *progress = self::progress();
    }
    s
}

pub fn clear_status() {
    if !is_running() {
        *STATE.lock().unwrap() = Status::Idle;
    }
}

pub fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// Sanitizes a track title/artist into a safe Windows/macOS/Linux filename stem.
pub fn safe_filename(artist: &str, title: &str) -> String {
    let raw = if artist.trim().is_empty() {
        format!("{title} (Instrumental)")
    } else {
        format!("{artist} - {title} (Instrumental)")
    };
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.');
    if trimmed.is_empty() { "Instrumental.wav".to_owned() } else { format!("{trimmed}.wav") }
}

/// Starts exporting `shared` to `out_path` on a background thread.
/// Returns `false` if another export is already running.
pub fn start(shared: Arc<Shared>, out_path: PathBuf, title: String, voc_level: f32, inst_level: f32, model_idx: u8) -> bool {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    CANCEL.store(false, Ordering::Relaxed);
    PROGRESS.store(0f32.to_bits(), Ordering::Relaxed);
    *STATE.lock().unwrap() = Status::Running { progress: 0.0 };

    let res = std::thread::Builder::new().name("sing-export".into()).spawn(move || {
        let out = run_export(shared, &out_path, voc_level, inst_level, model_idx);
        match out {
            Ok(()) => {
                PROGRESS.store(1f32.to_bits(), Ordering::Relaxed);
                *STATE.lock().unwrap() = Status::Done { path: out_path, title };
            }
            Err(_) if CANCEL.load(Ordering::Relaxed) => {
                let _ = std::fs::remove_file(&out_path);
                *STATE.lock().unwrap() = Status::Idle;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&out_path);
                log::warn!("sing export failed: {e:#}");
                *STATE.lock().unwrap() = Status::Failed(format!("{e:#}"));
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    if res.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
        *STATE.lock().unwrap() = Status::Failed("Could not start export thread".to_owned());
        return false;
    }
    true
}

fn run_export(shared: Arc<Shared>, out_path: &Path, voc_level: f32, inst_level: f32, model_idx: u8) -> anyhow::Result<()> {
    let mut dec = crate::stream::decoder(shared.clone(), true).context("open audio decoder")?;
    let ch = dec.channels().get() as usize;
    let rate = dec.sample_rate().get();
    if !(1..=2).contains(&ch) {
        bail!("unsupported channel count: {ch}");
    }
    let total_frames = ((shared.length_ms() as f64 / 1000.0) * rate as f64).round() as u64;
    let (seg, ov) = super::source::segment(&super::MODELS[(model_idx as usize).min(super::MODELS.len() - 1)], rate);

    let file = File::create(out_path).context("create WAV file")?;
    let mut writer = BufWriter::with_capacity(1 << 18, file);
    write_wav_header(&mut writer, rate, ch as u16, 0)?;

    let mut written_samples: u64 = 0;
    let voc_gain = voc_level.clamp(0.0, 1.0);
    let inst_gain = inst_level.clamp(0.0, 2.0);
    let gone = || CANCEL.load(Ordering::Relaxed);

    super::source::run(
        &mut dec,
        ch,
        seg,
        ov,
        0,
        &CANCEL,
        |l, r| {
            if gone() {
                bail!("cancelled");
            }
            super::separate(rate, l, r, &|| !gone())
        },
        |block| {
            if gone() {
                return false;
            }
            let mut buf = Vec::with_capacity(block.mix.len() * 2);
            for (x, v) in block.mix.iter().zip(&block.voc) {
                let inst = *x - *v;
                let y = (inst * inst_gain + *v * voc_gain).clamp(-1.0, 1.0);
                let s = (y * i16::MAX as f32).round() as i16;
                buf.extend_from_slice(&s.to_le_bytes());
            }
            if writer.write_all(&buf).is_err() {
                return false;
            }
            written_samples += block.mix.len() as u64;
            if total_frames > 0 {
                let p = ((block.start + block.frames as u64) as f32 / total_frames as f32).clamp(0.0, 0.99);
                PROGRESS.store(p.to_bits(), Ordering::Relaxed);
            }
            true
        },
    )?;

    if gone() {
        bail!("cancelled");
    }
    writer.flush().context("flush WAV data")?;
    drop(writer);

    // Patch final RIFF/data byte lengths in the 44-byte header.
    let data_bytes = (written_samples * 2).min(u32::MAX as u64) as u32;
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::OpenOptions::new().write(true).open(out_path).context("finalize WAV header")?;
    f.seek(SeekFrom::Start(0))?;
    write_wav_header(&mut f, rate, ch as u16, data_bytes)?;
    f.flush()?;
    Ok(())
}

/// Writes a standard 44-byte RIFF/WAVE 16-bit PCM header.
pub fn write_wav_header(w: &mut impl Write, sample_rate: u32, channels: u16, data_bytes: u32) -> std::io::Result<()> {
    let block_align = channels * 2;
    let byte_rate = sample_rate * block_align as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    w.write_all(b"RIFF")?;
    w.write_all(&riff_size.to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?; // PCM chunk size
    w.write_all(&1u16.to_le_bytes())?; // PCM format
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?; // bits per sample
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid_44_bytes() {
        let mut buf = Vec::new();
        write_wav_header(&mut buf, 48_000, 2, 192_000).unwrap();
        assert_eq!(buf.len(), 44);
        assert_eq!(&buf[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 192_036);
        assert_eq!(&buf[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(buf[22..24].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(buf[24..28].try_into().unwrap()), 48_000);
        assert_eq!(&buf[36..40], b"data");
        assert_eq!(u32::from_le_bytes(buf[40..44].try_into().unwrap()), 192_000);
    }

    #[test]
    fn safe_filename_strips_invalid_chars() {
        assert_eq!(safe_filename("AC/DC", "Back: In *Black*?"), "AC_DC - Back_ In _Black__ (Instrumental).wav");
        assert_eq!(safe_filename("", "Solo"), "Solo (Instrumental).wav");
    }
}
