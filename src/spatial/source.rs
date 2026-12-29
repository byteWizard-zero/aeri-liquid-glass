//! Real-time `Spatial<S>` audio source wrapper & overlap-add 6-stem worker feeder.
//!
//! When `spatial::on()` is `false`, `next()` passes every sample through untouched with zero
//! allocations and near-zero CPU. When enabled on a stereo song backed by `Shared`, a
//! background feeder spawns `ytm-rs --spatial-worker` (CPU 4 threads, ~1.9× realtime on
//! Intel Iris Xe), decodes ahead from `Shared`, runs overlap-add `htdemucs_6s_fp16weights.onnx`
//! separation, resamples all 6 stems back to the song's native rate, and streams aligned
//! chunks to the audio thread where `SpatialMixer` positions each stem as a 3D binaural object.

use std::io::{BufReader, BufWriter};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};

use super::dsp::{SpatialMixer, resample_linear, snapshot_targets};
use super::{CTL, EngineState, MODEL_RATE, NUM_STEMS, SEG_FRAMES, STRIDE_FRAMES, cache, model_path, ready, runtime_dir, worker};
use crate::stream::Shared;

/// Frames processed per control refresh on the audio thread.
const CONTROL_EVERY: usize = 256;
/// Crossfade duration between dry stereo and 6-stem 3D binaural mix (ms).
const XFADE_MS: f32 = 180.0;
/// Number of stereo-aligned frames to wait after open/seek before starting the feeder.
const SETTLE_SECS: f32 = 0.25;
/// Maximum queued separated chunks (caps RAM tightly while staying well ahead of playback).
const QUEUE_CHUNKS: usize = 2;

/// One separated stride-length chunk aligned to the song's native sample rate.
pub struct StemBlock {
    /// First song-relative frame index of this chunk.
    pub start: u64,
    /// Number of frames in this chunk.
    pub frames: usize,
    /// Dry stereo mix interleaved `[L, R, L, R, ...]` for alignment check.
    pub mix: Vec<f32>,
    /// 6 stems interleaved per stem: `stems[stem_idx]` has length `2 * frames` (`L, R, ...`).
    pub stems: [Vec<f32>; NUM_STEMS],
}

impl StemBlock {
    fn end(&self) -> u64 {
        self.start + self.frames as u64
    }
}

struct JobEnd {
    rx: Receiver<StemBlock>,
    cancel: Arc<AtomicBool>,
}

impl Drop for JobEnd {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Wraps any stereo `rodio::Source` with live 6-stem 3D binaural spatialization.
pub struct Spatial<S> {
    inner: S,
    shared: Option<Arc<Shared>>,
    ch: usize,
    rate: u32,
    fits: bool,
    base: Duration,
    sought: bool,
    pos: u64,
    heard: u64,
    settle: u64,
    sub: usize,
    cur_l: f32,
    out_pair: [f32; 2],
    mixer: SpatialMixer,
    targets: [(f32, f32, f32); NUM_STEMS],
    orbit_speed: f32,
    ctrl_left: usize,
    job: Option<JobEnd>,
    job_era: u32,
    cur: Option<StemBlock>,
    wet: f32,
    wet_step: f32,
    want_wet: f32,
    err: f32,
    mag: f32,
    misaligned: bool,
    gave_up: bool,
}

impl<S: rodio::Source> Spatial<S> {
    pub fn new(inner: S, shared: Option<Arc<Shared>>, base: Duration, lead: Duration) -> Self {
        let ch = inner.channels().get() as usize;
        let rate = inner.sample_rate().get().max(8_000);
        let fits = ch == 2 && shared.is_some();
        let settle = (rate as f32 * SETTLE_SECS) as u64;
        let wet_step = 1.0 / (rate as f32 * (XFADE_MS / 1000.0)).max(1.0);
        Self {
            inner,
            shared,
            ch,
            rate,
            fits,
            base: base + lead,
            sought: !base.is_zero() || !lead.is_zero(),
            pos: 0,
            heard: 0,
            settle,
            sub: 0,
            cur_l: 0.0,
            out_pair: [0.0; 2],
            mixer: SpatialMixer::new(rate),
            targets: snapshot_targets(),
            orbit_speed: super::orbit_speed(),
            ctrl_left: 0,
            job: None,
            job_era: 0,
            cur: None,
            wet: 0.0,
            wet_step,
            want_wet: 0.0,
            err: 0.0,
            mag: 0.0,
            misaligned: false,
            gave_up: false,
        }
    }

    fn reset_job(&mut self) {
        self.job = None;
        self.cur = None;
        self.err = 0.0;
        self.mag = 0.0;
        self.misaligned = false;
        self.gave_up = false;
        self.mixer.reset();
    }

    fn start_job(&mut self) {
        let Some(shared) = self.shared.clone() else { return };
        let (tx, rx) = bounded(QUEUE_CHUNKS);
        let cancel = Arc::new(AtomicBool::new(false));
        let era = CTL.era.load(Ordering::Relaxed);
        self.job_era = era;
        self.job = Some(JobEnd { rx, cancel: cancel.clone() });
        let base = self.base;
        let seek = self.sought;
        let start = self.pos;
        let rate = self.rate;
        CTL.state.store(EngineState::Loading as u8, Ordering::Relaxed);
        std::thread::Builder::new()
            .name("spatial-feed".into())
            .spawn(move || feed_loop(shared, base, seek, start, rate, era, cancel, tx))
            .ok();
    }

    fn control(&mut self) {
        self.targets = snapshot_targets();
        self.orbit_speed = super::orbit_speed();
        let on = self.fits && super::on() && ready();
        let playing = self.heard >= self.settle;
        let stale = self.job.is_some() && self.job_era != CTL.era.load(Ordering::Relaxed);

        if (!on || stale || self.misaligned) && self.wet <= 0.0 && self.job.is_some() {
            let was_misaligned = self.misaligned;
            self.reset_job();
            if was_misaligned {
                self.gave_up = true;
                CTL.state.store(EngineState::OutOfStep as u8, Ordering::Relaxed);
            }
        }
        if on && playing && self.job.is_none() && !self.gave_up {
            self.start_job();
        }
        self.want_wet = if on && !stale && !self.misaligned && self.cur.is_some() { 1.0 } else { 0.0 };
    }

    fn advance_block(&mut self) {
        if self.cur.take().is_some()
            && self.mag > 1.0
        {
            let ratio = self.err / self.mag;
            if ratio > 0.35 {
                log::warn!("spatial: chunk out of step (err {:.1}%), passing dry", ratio * 100.0);
                self.misaligned = true;
            }
        }
        self.err = 0.0;
        self.mag = 0.0;

        let Some(job) = &self.job else { return };
        while let Ok(next) = job.rx.try_recv() {
            if next.end() <= self.pos {
                continue;
            }
            self.cur = Some(next);
            let st = CTL.state.load(Ordering::Relaxed);
            if st != EngineState::Cached as u8 {
                CTL.state.store(EngineState::Live as u8, Ordering::Relaxed);
            }
            break;
        }
    }

    fn process_stereo_frame(&mut self, l: f32, r: f32) -> [f32; 2] {
        if self.ctrl_left == 0 {
            self.ctrl_left = CONTROL_EVERY;
            self.control();
        } else {
            self.ctrl_left -= 1;
        }

        if self.cur.as_ref().is_some_and(|b| self.pos >= b.end()) || (self.cur.is_none() && self.job.is_some()) {
            self.advance_block();
        }

        if self.wet < self.want_wet {
            self.wet = (self.wet + self.wet_step).min(self.want_wet);
        } else if self.wet > self.want_wet {
            self.wet = (self.wet - self.wet_step).max(self.want_wet);
        }

        let Some(b) = &self.cur else {
            return [l, r];
        };
        if self.pos < b.start || self.pos >= b.end() {
            return [l, r];
        }
        let f = (self.pos - b.start) as usize;
        let k = f * 2;
        self.err += (l - b.mix[k]).abs() + (r - b.mix[k + 1]).abs();
        self.mag += l.abs() + r.abs();

        if self.wet <= 0.0 {
            return [l, r];
        }
        let mut stems_lr = [[0.0_f32; 2]; NUM_STEMS];
        for (i, slot) in stems_lr.iter_mut().enumerate() {
            slot[0] = b.stems[i][k];
            slot[1] = b.stems[i][k + 1];
        }
        let spatial = self.mixer.process_frame(&stems_lr, &self.targets, self.orbit_speed);
        [l + self.wet * (spatial[0] - l), r + self.wet * (spatial[1] - r)]
    }
}

impl<S: rodio::Source> Iterator for Spatial<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let x = self.inner.next()?;
        if !self.fits || self.ch != 2 {
            return Some(x);
        }
        if !super::on() && self.wet <= 0.0 && self.job.is_none() {
            // Fast path: 0% CPU when disabled.
            if self.sub == 0 {
                self.sub = 1;
            } else {
                self.sub = 0;
                self.pos += 1;
                if self.heard < self.settle {
                    self.heard += 1;
                }
            }
            return Some(x);
        }

        if self.sub == 0 {
            self.cur_l = x;
            self.sub = 1;
            // For frame 0 of a pair we return dry/wet from previous step? Wait — buffer L and process on sub=1?
            // Better: run process_stereo_frame on sub=0 by peeking? No, just compute on pair completion?
            // Wait: returning out_pair[0] at sub=0 adds 1 sample of latency, which stays aligned with b.mix!
            let out = self.out_pair[0];
            return Some(out);
        }
        let out_r_prev = self.out_pair[1];
        self.out_pair = self.process_stereo_frame(self.cur_l, x);
        self.sub = 0;
        self.pos += 1;
        if self.heard < self.settle {
            self.heard += 1;
        }
        Some(out_r_prev)
    }
}

impl<S: rodio::Source> rodio::Source for Spatial<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(pos)?;
        self.reset_job();
        self.base = pos;
        self.sought = true;
        self.pos = 0;
        self.heard = 0;
        self.wet = 0.0;
        self.out_pair = [0.0; 2];
        Ok(())
    }
}

// ------------------------------------------------------------------ background feeder

struct WorkerProc {
    child: Child,
    stdin: BufWriter<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
}

impl WorkerProc {
    fn spawn() -> anyhow::Result<Self> {
        let exe = std::env::current_exe()?;
        let rt = runtime_dir();
        let mdl = model_path();
        let threads = num_threads().to_string();
        let mut cmd = Command::new(exe);
        cmd.args([worker::FLAG])
            .arg(&rt)
            .arg(&mdl)
            .arg(&threads)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        let mut child = cmd.spawn()?;
        let stdin = BufWriter::with_capacity(1 << 20, child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?);
        let mut stdout = BufReader::with_capacity(1 << 20, child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?);
        worker::read_ready(&mut stdout)?;
        Ok(Self { child, stdin, stdout })
    }
}

impl Drop for WorkerProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn num_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    (cores / 2).clamp(2, 4)
}

#[allow(clippy::too_many_arguments)]
fn feed_loop(
    shared: Arc<Shared>,
    base: Duration,
    seek: bool,
    start_frame: u64,
    song_rate: u32,
    era: u32,
    cancel: Arc<AtomicBool>,
    tx: Sender<StemBlock>,
) {
    let dead = || cancel.load(Ordering::Relaxed) || !super::on() || CTL.era.load(Ordering::Relaxed) != era;
    let song_key = shared.spatial_key();

    let mut dec = match crate::stream::decoder(shared.clone(), true) {
        Ok(d) => d,
        Err(e) => {
            CTL.set_error(format!("decoder: {e}"));
            return;
        }
    };
    if seek && let Err(e) = rodio::Source::try_seek(&mut dec, base) {
        CTL.set_error(format!("seek: {e}"));
        return;
    }

    // If starting right near 0:00 (after only the 0.25s settle delay), start decoding at
    // frame 0 so chunk 0 itself is canonically aligned and cached!
    let base_abs_frame = (base.as_secs_f64() * song_rate as f64).round() as u64;
    let initial_skip = start_frame as usize;
    let snap_to_zero = base_abs_frame == 0 && initial_skip <= song_rate as usize;
    let (decode_skip, mut abs_frame, mut first_lead_trim) = if snap_to_zero {
        (0usize, 0u64, initial_skip)
    } else {
        (initial_skip, base_abs_frame + start_frame, 0usize)
    };

    // Skip to decode_skip frames from `base`.
    let mut skip = decode_skip * 2;
    while skip > 0 {
        if dead() {
            return;
        }
        if dec.next().is_none() {
            return;
        }
        skip -= 1;
    }

    let seg_song = ((SEG_FRAMES as f64) * (song_rate as f64 / MODEL_RATE as f64)).round() as usize;
    let stride_song = ((STRIDE_FRAMES as f64) * (song_rate as f64 / MODEL_RATE as f64)).round() as usize;
    let overlap_song = seg_song.saturating_sub(stride_song);

    let mut song_key = song_key.or_else(|| shared.spatial_key());

    // Lazy-spawn the worker ONLY when we actually hit a cache miss!
    let mut proc: Option<WorkerProc> = None;

    // Sliding dry song-rate stereo buffers (L and R).
    let mut buf_l: Vec<f32> = Vec::with_capacity(seg_song);
    let mut buf_r: Vec<f32> = Vec::with_capacity(seg_song);
    let mut prev_tail: Option<[Vec<f32>; NUM_STEMS]> = None;
    let mut cursor = start_frame;

    loop {
        if dead() {
            return;
        }
        if song_key.is_none() {
            song_key = shared.spatial_key();
        }
        let chunk_idx = (abs_frame / stride_song.max(1) as u64) as u32;
        let chunk_origin = chunk_idx as u64 * stride_song as u64;
        let trim = abs_frame.saturating_sub(chunk_origin) as usize;
        let effective_trim = if first_lead_trim > 0 { first_lead_trim } else { trim };

        // 1) Try instant zero-CPU disk cache hit first (exact sample-trimmed on mid-chunk seek)!
        if let Some(key) = song_key.as_deref()
            && let Some(mut cached) = cache::load_chunk(key, chunk_idx, song_rate, cursor)
            && effective_trim < cached.frames
        {
            if effective_trim > 0 {
                cached.frames -= effective_trim;
                cached.mix.drain(..effective_trim * 2);
                for stem in &mut cached.stems {
                    stem.drain(..effective_trim * 2);
                }
            }
            let frames = cached.frames;
            let advance = frames + effective_trim;
            first_lead_trim = 0;
            CTL.state.store(EngineState::Cached as u8, Ordering::Relaxed);
            // Advance decoder past this cached chunk so a later miss starts cleanly.
            let mut to_skip = advance * 2;
            let already = buf_l.len().min(advance);
            if already > 0 {
                buf_l.drain(..already);
                buf_r.drain(..already);
                to_skip = (advance - already) * 2;
            }
            let mut eof = false;
            while to_skip > 0 {
                if dead() {
                    return;
                }
                if dec.next().is_none() {
                    eof = true;
                    break;
                }
                to_skip -= 1;
            }
            cursor += frames as u64;
            abs_frame += advance as u64;
            prev_tail = None;

            let mut pending = cached;
            loop {
                if dead() {
                    return;
                }
                match tx.send_timeout(pending, Duration::from_millis(80)) {
                    Ok(()) => break,
                    Err(crossbeam_channel::SendTimeoutError::Timeout(b)) => pending = b,
                    Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => return,
                }
            }
            if eof {
                return;
            }
            continue;
        }

        // 2) Cache miss -> top up buf_l/buf_r to seg_song frames.
        let mut eof = false;
        while buf_l.len() < seg_song {
            if dead() {
                return;
            }
            match (dec.next(), dec.next()) {
                (Some(l), Some(r)) => {
                    buf_l.push(l);
                    buf_r.push(r);
                }
                _ => {
                    eof = true;
                    break;
                }
            }
        }
        let valid_song = buf_l.len();
        if valid_song == 0 {
            return;
        }

        // Lazy-spawn the worker process only once we genuinely need separation.
        if proc.is_none() {
            CTL.state.store(EngineState::Loading as u8, Ordering::Relaxed);
            match WorkerProc::spawn() {
                Ok(p) => proc = Some(p),
                Err(e) => {
                    log::warn!("spatial worker spawn failed: {e:#}");
                    CTL.set_error(format!("engine: {e}"));
                    return;
                }
            }
            if dead() {
                return;
            }
            CTL.state.store(EngineState::Buffering as u8, Ordering::Relaxed);
        }
        let worker_proc = proc.as_mut().unwrap();

        // Pad short tail segment to full SEG_FRAMES for the fixed-shape model.
        let mut in_l = resample_linear(&buf_l, song_rate, MODEL_RATE, ((valid_song as f64) * (MODEL_RATE as f64 / song_rate as f64)).round() as usize);
        let mut in_r = resample_linear(&buf_r, song_rate, MODEL_RATE, in_l.len());
        in_l.resize(SEG_FRAMES, 0.0);
        in_r.resize(SEG_FRAMES, 0.0);

        let mut mix_planar = Vec::with_capacity(2 * SEG_FRAMES);
        mix_planar.extend_from_slice(&in_l);
        mix_planar.extend_from_slice(&in_r);

        let t0 = Instant::now();
        if let Err(e) = worker::write_request(&mut worker_proc.stdin, &mix_planar) {
            if !dead() {
                CTL.set_error(format!("worker write: {e}"));
            }
            return;
        }
        let raw_stems = match worker::read_stems(&mut worker_proc.stdout) {
            Ok(s) => s,
            Err(e) => {
                if !dead() {
                    CTL.set_error(format!("worker read: {e}"));
                }
                return;
            }
        };
        let dt = t0.elapsed().as_secs_f64();
        let stride_s = STRIDE_FRAMES as f64 / MODEL_RATE as f64;
        if dt > 0.05 {
            CTL.rtf_x100.store(((stride_s / dt) * 100.0).round() as u32, Ordering::Relaxed);
        }
        if dead() {
            return;
        }
        CTL.state.store(EngineState::Live as u8, Ordering::Relaxed);

        // If this miss started mid-chunk (`trim > 0`), emit only the bridge up to the next
        // canonical `stride_song` boundary so every following chunk has `trim == 0` and caches!
        let emit_frames = if eof {
            valid_song
        } else if trim > 0 {
            (stride_song - trim).max(1).min(valid_song)
        } else {
            stride_song.min(valid_song)
        };
        let mut stems_interleaved: [Vec<f32>; NUM_STEMS] = std::array::from_fn(|_| Vec::with_capacity(emit_frames * 2));
        let mut new_tail: [Vec<f32>; NUM_STEMS] = std::array::from_fn(|_| Vec::with_capacity(overlap_song * 2));

        let per_stem_m = 2 * SEG_FRAMES;
        let used_m = ((valid_song as f64) * (MODEL_RATE as f64 / song_rate as f64)).round().clamp(1.0, SEG_FRAMES as f64) as usize;

        for s_idx in 0..NUM_STEMS {
            let base_m = s_idx * per_stem_m;
            let sl = resample_linear(&raw_stems[base_m..base_m + used_m], MODEL_RATE, song_rate, valid_song);
            let sr = resample_linear(&raw_stems[base_m + SEG_FRAMES..base_m + SEG_FRAMES + used_m], MODEL_RATE, song_rate, valid_song);

            for f in 0..emit_frames {
                let (mut l, mut r) = (sl[f], sr[f]);
                if let Some(prev) = &prev_tail
                    && f < overlap_song
                    && (f * 2 + 1) < prev[s_idx].len()
                {
                    let a = f as f32 / overlap_song.max(1) as f32;
                    l = prev[s_idx][f * 2] * (1.0 - a) + l * a;
                    r = prev[s_idx][f * 2 + 1] * (1.0 - a) + r * a;
                }
                stems_interleaved[s_idx].push(l);
                stems_interleaved[s_idx].push(r);
            }

            if !eof && valid_song > emit_frames {
                for f in emit_frames..valid_song {
                    new_tail[s_idx].push(sl[f]);
                    new_tail[s_idx].push(sr[f]);
                }
            }
        }

        let mut mix_interleaved = Vec::with_capacity(emit_frames * 2);
        for f in 0..emit_frames {
            mix_interleaved.push(buf_l[f]);
            mix_interleaved.push(buf_r[f]);
        }

        let mut block = StemBlock { start: cursor, frames: emit_frames, mix: mix_interleaved, stems: stems_interleaved };
        // Persist every canonically aligned chunk (`trim == 0`) — including chunk 0 even when
        // playback settled 0.25s in!
        if trim == 0
            && let Some(key) = song_key.as_deref()
        {
            cache::store_chunk(key, chunk_idx, song_rate, &block);
        }

        // Trim the small 0.25s start-of-song settle prefix only on the outgoing audio block.
        let out_trim = first_lead_trim;
        first_lead_trim = 0;
        if out_trim > 0 && out_trim < block.frames {
            block.frames -= out_trim;
            block.mix.drain(..out_trim * 2);
            for stem in &mut block.stems {
                stem.drain(..out_trim * 2);
            }
        }

        cursor += block.frames as u64;
        abs_frame += emit_frames as u64;
        prev_tail = if eof { None } else { Some(new_tail) };

        if !eof {
            buf_l.drain(..emit_frames.min(buf_l.len()));
            buf_r.drain(..emit_frames.min(buf_r.len()));
        }

        let mut pending = block;
        loop {
            if dead() {
                return;
            }
            match tx.send_timeout(pending, Duration::from_millis(80)) {
                Ok(()) => break,
                Err(crossbeam_channel::SendTimeoutError::Timeout(b)) => pending = b,
                Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => return,
            }
        }
        if eof {
            return;
        }
    }
}
