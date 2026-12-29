//! 6-Stem 3D Spatial Audio Studio (`v10.5.0`).
//!
//! Splits any playing song locally into **6 real isolated stems** (`drums`, `bass`, `other`,
//! `vocals`, `guitar`, `piano`) via `htdemucs_6s_fp16weights.onnx` (130.11 MB, CPU 4 threads,
//! ~1.9× realtime on Iris Xe laptops with 0% GPU contention), then positions each stem as a
//! true **3D binaural (HRTF-style) audio object** around the listener's head.

pub mod cache;
pub mod dsp;
pub mod source;
pub mod worker;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

pub use source::Spatial;

/// Number of real separated stems produced by `htdemucs_6s`.
pub const NUM_STEMS: usize = 6;
/// Model native sample rate (Hz).
pub const MODEL_RATE: u32 = 44_100;
/// Model fixed segment length: 7.8 s @ 44.1 kHz.
pub const SEG_FRAMES: usize = 343_980;
/// 25% overlap between consecutive segments.
pub const OVERLAP_FRAMES: usize = SEG_FRAMES / 4; // 85,995
/// Stride between consecutive segments: 5.85 s.
pub const STRIDE_FRAMES: usize = SEG_FRAMES - OVERLAP_FRAMES; // 257,985

/// Exact `htdemucs_6s` output order.
pub const STEM_NAMES: [&str; NUM_STEMS] = ["Drums", "Bass", "Other", "Vocals", "Guitar", "Piano"];
pub const STEM_COLORS: [[u8; 3]; NUM_STEMS] = [
    [255, 110, 92],  // Drums — coral
    [255, 198, 78],  // Bass — warm gold
    [168, 130, 255], // Other — violet
    [82, 214, 255],  // Vocals — sky
    [82, 232, 168],  // Guitar — mint
    [255, 118, 196], // Piano — rose
];

pub const MODEL_FILE: &str = "htdemucs_6s_fp16weights.onnx";
pub const MODEL_URL: &str = "https://huggingface.co/StemSplitio/htdemucs-6s-onnx/resolve/main/htdemucs_6s_fp16weights.onnx";
pub const MODEL_SHA256: &str = "7ce55792e2231c93fbf92de95f5fd5b3a5e6c89f7db690dfd693e8f1dce56869";
pub const MODEL_SIZE: u64 = 136_428_532;

/// Runtime status reported from the worker / feeder to the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EngineState {
    Off = 0,
    Loading = 1,
    Buffering = 2,
    Live = 3,
    OutOfStep = 4,
    Error = 5,
    Cached = 6,
}

impl EngineState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Loading,
            2 => Self::Buffering,
            3 => Self::Live,
            4 => Self::OutOfStep,
            5 => Self::Error,
            6 => Self::Cached,
            _ => Self::Off,
        }
    }
}

/// Curated 3D object-positioning presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    StudioStage,
    ConcertHall,
    Orbit8D,
    Instrumental3D,
    StereoFlat,
}

impl Preset {
    pub const ALL: [Self; 5] = [Self::StudioStage, Self::ConcertHall, Self::Orbit8D, Self::Instrumental3D, Self::StereoFlat];

    pub fn label(self) -> &'static str {
        match self {
            Self::StudioStage => "Studio Stage",
            Self::ConcertHall => "Concert Hall",
            Self::Orbit8D => "8D Orbit",
            Self::Instrumental3D => "Instrumental 3D",
            Self::StereoFlat => "Stereo Flat",
        }
    }
}

/// Atomic lock-free per-stem parameters read directly by the audio thread.
pub struct StemAtomic {
    /// Azimuth in degrees (-180..=180; 0 = front, -90 = left, +90 = right).
    azimuth: AtomicU32,
    /// Distance (0.25..=1.6; 1.0 = natural stage).
    distance: AtomicU32,
    /// Gain (0.0..=2.0; 1.0 = unity).
    gain: AtomicU32,
    mute: AtomicBool,
    solo: AtomicBool,
}

impl StemAtomic {
    const fn new(az: f32, dist: f32, gain: f32) -> Self {
        Self {
            azimuth: AtomicU32::new(az.to_bits()),
            distance: AtomicU32::new(dist.to_bits()),
            gain: AtomicU32::new(gain.to_bits()),
            mute: AtomicBool::new(false),
            solo: AtomicBool::new(false),
        }
    }
}

/// Snapshot of one stem's 3D state (safe to copy).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StemState {
    pub azimuth: f32,
    pub distance: f32,
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
}

/// Global lock-free controller shared between UI, feeder, and audio thread.
pub struct Ctl {
    pub on: AtomicBool,
    pub orbit_speed: AtomicU32,
    pub state: AtomicU8,
    pub rtf_x100: AtomicU32,
    pub era: AtomicU32,
    pub stems: [StemAtomic; NUM_STEMS],
    last_error: Mutex<Option<String>>,
}

impl Ctl {
    const fn new() -> Self {
        Self {
            on: AtomicBool::new(false),
            orbit_speed: AtomicU32::new(0.0_f32.to_bits()),
            state: AtomicU8::new(EngineState::Off as u8),
            rtf_x100: AtomicU32::new(0),
            era: AtomicU32::new(0),
            // Default: Studio Stage — all 6 orbs cleanly separated & draggable around listener head.
            stems: [
                StemAtomic::new(180.0, 0.92, 1.0),   // Drums — rear center (stage kit behind listener)
                StemAtomic::new(-24.0, 1.08, 1.05),  // Bass — slight left-front anchor
                StemAtomic::new(128.0, 1.25, 0.95),  // Other — wide rear-right ambience
                StemAtomic::new(0.0, 0.52, 1.08),    // Vocals — intimate dead-front
                StemAtomic::new(-72.0, 0.96, 1.05),  // Guitar — wide left
                StemAtomic::new(68.0, 0.96, 1.05),   // Piano — wide right
            ],
            last_error: Mutex::new(None),
        }
    }

    pub fn stem(&self, i: usize) -> StemState {
        let s = &self.stems[i.min(NUM_STEMS - 1)];
        StemState {
            azimuth: f32::from_bits(s.azimuth.load(Ordering::Relaxed)),
            distance: f32::from_bits(s.distance.load(Ordering::Relaxed)),
            gain: f32::from_bits(s.gain.load(Ordering::Relaxed)),
            mute: s.mute.load(Ordering::Relaxed),
            solo: s.solo.load(Ordering::Relaxed),
        }
    }

    pub fn set_pos(&self, i: usize, azimuth: f32, distance: f32) {
        if let Some(s) = self.stems.get(i) {
            let az = wrap_azimuth(azimuth);
            s.azimuth.store(az.to_bits(), Ordering::Relaxed);
            s.distance.store(distance.clamp(0.25, 1.6).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn set_gain(&self, i: usize, gain: f32) {
        if let Some(s) = self.stems.get(i) {
            s.gain.store(gain.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn set_mute(&self, i: usize, mute: bool) {
        if let Some(s) = self.stems.get(i) {
            s.mute.store(mute, Ordering::Relaxed);
        }
    }

    pub fn set_solo(&self, i: usize, solo: bool) {
        if let Some(s) = self.stems.get(i) {
            s.solo.store(solo, Ordering::Relaxed);
        }
    }

    pub fn set_error(&self, msg: impl Into<String>) {
        self.state.store(EngineState::Error as u8, Ordering::Relaxed);
        if let Ok(mut e) = self.last_error.lock() {
            *e = Some(msg.into());
        }
    }

    pub fn clear_error(&self) {
        if let Ok(mut e) = self.last_error.lock() {
            *e = None;
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }
}

pub static CTL: Ctl = Ctl::new();

pub fn wrap_azimuth(deg: f32) -> f32 {
    if !deg.is_finite() {
        return 0.0;
    }
    let mut a = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if a <= -180.0 {
        a = 180.0;
    }
    a
}

pub fn on() -> bool {
    CTL.on.load(Ordering::Relaxed)
}

pub fn set_on(on: bool) {
    if on {
        // Mutual exclusion with 2-stem Sing so both heavy ONNX models never fight.
        crate::sing::set_on(false);
    }
    if CTL.on.swap(on, Ordering::Relaxed) != on {
        CTL.era.fetch_add(1, Ordering::Relaxed);
    }
    if on {
        CTL.clear_error();
        CTL.state.store(EngineState::Loading as u8, Ordering::Relaxed);
    } else {
        CTL.state.store(EngineState::Off as u8, Ordering::Relaxed);
        CTL.rtf_x100.store(0, Ordering::Relaxed);
    }
}

pub fn state() -> EngineState {
    EngineState::from_u8(CTL.state.load(Ordering::Relaxed))
}

pub fn rtf() -> f32 {
    CTL.rtf_x100.load(Ordering::Relaxed) as f32 / 100.0
}

pub fn last_error() -> Option<String> {
    CTL.last_error()
}

pub fn orbit_speed() -> f32 {
    f32::from_bits(CTL.orbit_speed.load(Ordering::Relaxed))
}

pub fn set_orbit_speed(deg_per_sec: f32) {
    CTL.orbit_speed.store(deg_per_sec.clamp(0.0, 90.0).to_bits(), Ordering::Relaxed);
}

pub fn apply_preset(p: Preset) {
    let layout: [(f32, f32, f32, bool); NUM_STEMS] = match p {
        // (azimuth, distance, gain, mute)
        Preset::StudioStage => [
            (180.0, 0.92, 1.0, false),   // Drums
            (-24.0, 1.08, 1.05, false),  // Bass
            (128.0, 1.25, 0.95, false),  // Other
            (0.0, 0.52, 1.08, false),    // Vocals
            (-72.0, 0.96, 1.05, false),  // Guitar
            (68.0, 0.96, 1.05, false),   // Piano
        ],
        Preset::ConcertHall => [
            (0.0, 1.32, 1.0, false),
            (0.0, 0.85, 1.05, false),
            (130.0, 1.42, 1.1, false),
            (0.0, 0.75, 1.12, false),
            (-78.0, 1.22, 1.08, false),
            (78.0, 1.22, 1.08, false),
        ],
        Preset::Orbit8D => [
            (180.0, 1.0, 1.0, false),
            (0.0, 0.78, 1.05, false),
            (110.0, 1.15, 1.0, false),
            (0.0, 0.65, 1.08, false),
            (-65.0, 0.95, 1.05, false),
            (65.0, 0.95, 1.05, false),
        ],
        Preset::Instrumental3D => [
            (0.0, 0.98, 1.08, false),
            (0.0, 0.70, 1.10, false),
            (135.0, 1.22, 1.05, false),
            (0.0, 0.60, 0.0, true), // Vocals muted!
            (-62.0, 0.88, 1.12, false),
            (62.0, 0.88, 1.12, false),
        ],
        Preset::StereoFlat => [
            (0.0, 0.6, 1.0, false),
            (0.0, 0.6, 1.0, false),
            (0.0, 0.6, 1.0, false),
            (0.0, 0.6, 1.0, false),
            (0.0, 0.6, 1.0, false),
            (0.0, 0.6, 1.0, false),
        ],
    };
    for (i, (az, dist, gain, mute)) in layout.into_iter().enumerate() {
        CTL.set_pos(i, az, dist);
        CTL.set_gain(i, gain);
        CTL.set_mute(i, mute);
        CTL.set_solo(i, false);
    }
    set_orbit_speed(if p == Preset::Orbit8D { 18.0 } else { 0.0 });
}

/// Model path inside Sing's shared `models/` directory.
pub fn model_path() -> PathBuf {
    crate::sing::dir().join("models").join(MODEL_FILE)
}

/// Runtime directory containing `onnxruntime.dll` (shared with Sing).
pub fn runtime_dir() -> PathBuf {
    crate::sing::dir().join("onnxruntime-1.24.4-dml")
}

pub fn runtime_installed() -> bool {
    runtime_dir().join(crate::sing::install::RUNTIME_LIB).is_file()
}

pub fn model_installed() -> bool {
    model_path().is_file()
}

pub fn ready() -> bool {
    cfg!(windows) && runtime_installed() && model_installed()
}

/// Background downloader state for the 130.11 MB `htdemucs_6s_fp16weights.onnx` file.
#[derive(Default)]
struct DlState {
    busy: bool,
    done: u64,
    total: u64,
    err: Option<String>,
}

fn dl_state() -> &'static Mutex<DlState> {
    static S: OnceLock<Mutex<DlState>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(DlState::default()))
}

pub fn download_status() -> (bool, u64, u64, Option<String>) {
    dl_state()
        .lock()
        .map(|s| (s.busy, s.done, s.total, s.err.clone()))
        .unwrap_or((false, 0, 0, None))
}

/// Downloads `htdemucs_6s_fp16weights.onnx` with SHA-256 verification on a background thread.
pub fn start_download() {
    let mut s = dl_state().lock().unwrap();
    if s.busy {
        return;
    }
    s.busy = true;
    s.done = 0;
    s.total = MODEL_SIZE;
    s.err = None;
    drop(s);

    std::thread::Builder::new()
        .name("spatial-dl".into())
        .spawn(|| {
            let res = download_blocking();
            let mut s = dl_state().lock().unwrap();
            s.busy = false;
            if let Err(e) = res {
                log::warn!("spatial model download failed: {e:#}");
                s.err = Some(e.to_string());
            }
        })
        .ok();
}

fn download_blocking() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(download_async())
}

async fn download_async() -> anyhow::Result<()> {
    let dest = model_path();
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = dest.with_extension("onnx.part");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    let mut resp = client.get(MODEL_URL).send().await?.error_for_status()?;
    if let Some(len) = resp.content_length()
        && let Ok(mut s) = dl_state().lock()
    {
        s.total = len;
    }
    let mut file = std::fs::File::create(&tmp)?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    while let Some(chunk) = resp.chunk().await? {
        file.write_all(&chunk)?;
        hasher.update(&chunk);
        done += chunk.len() as u64;
        if let Ok(mut s) = dl_state().lock() {
            s.done = done;
        }
    }
    file.flush()?;
    drop(file);
    let got = format!("{:x}", hasher.finalize());
    if got != MODEL_SHA256 {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("SHA-256 mismatch (got {got})");
    }
    std::fs::rename(&tmp, &dest)?;
    log::info!("spatial: installed {MODEL_FILE} ({done} bytes, SHA-256 verified)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn azimuth_wraps_cleanly() {
        assert_eq!(wrap_azimuth(0.0), 0.0);
        assert_eq!(wrap_azimuth(190.0), -170.0);
        assert_eq!(wrap_azimuth(-190.0), 170.0);
        assert_eq!(wrap_azimuth(f32::NAN), 0.0);
    }

    #[test]
    fn presets_cover_all_stems() {
        for p in Preset::ALL {
            apply_preset(p);
            for i in 0..NUM_STEMS {
                let st = CTL.stem(i);
                assert!(st.azimuth.is_finite() && st.distance >= 0.25 && st.distance <= 1.6);
                assert!(st.gain >= 0.0 && st.gain <= 2.0);
            }
        }
        apply_preset(Preset::StudioStage);
    }
}
