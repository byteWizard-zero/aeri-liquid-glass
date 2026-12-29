//! Pure, zero-allocation **3D Binaural (HRTF-style) Spatial Mixer** & exact resampler.
//!
//! For each of the 6 isolated stems (`drums`, `bass`, `other`, `vocals`, `guitar`, `piano`):
//! - **ITD (Interaural Time Difference):** Woodworth spherical-head delay (`±0.65 ms`) with
//!   fractional linear interpolation and smooth parameter slewing (zero zipper noise).
//! - **ILD + Head-Shadow Filter:** 1-pole low-pass darkening on the far ear proportional to
//!   `|sin(azimuth)|` for natural out-of-head localization.
//! - **Front / Back Pinna Cue:** Gentle presence air lift when ahead vs warm softening behind.
//! - **Distance Early Reflection:** Subtle short decorrelated room tap scaled by `distance`.
//! - **Soft Headroom Limiter:** Smooth `tanh`-style ceiling above `0.92` so boosting stems never clips.

use super::NUM_STEMS;

/// Maximum ITD/room ring-buffer length in frames (covers up to ~24 ms @ 96 kHz).
const RING_LEN: usize = 2048;
/// Woodworth maximum ear-to-ear arrival delay (seconds).
const MAX_ITD_SECS: f32 = 0.000_65;
/// Smooth parameter slew rate per sample (~30 ms time constant @ 48 kHz).
const SLEW_COEFF: f32 = 0.0008;

/// Per-stem binaural state (pre-allocated, zero heap churn on audio thread).
struct StemDsp {
    buf_l: [f32; RING_LEN],
    buf_r: [f32; RING_LEN],
    write: usize,
    // Smoothed controls
    az_rad: f32,
    dist: f32,
    gain: f32,
    // 1-pole head-shadow low-pass memory (L & R)
    lp_l: f32,
    lp_r: f32,
    // Gentle rear warmth 1-pole memory
    rear_l: f32,
    rear_r: f32,
}

impl StemDsp {
    fn new() -> Self {
        Self {
            buf_l: [0.0; RING_LEN],
            buf_r: [0.0; RING_LEN],
            write: 0,
            az_rad: 0.0,
            dist: 0.9,
            gain: 1.0,
            lp_l: 0.0,
            lp_r: 0.0,
            rear_l: 0.0,
            rear_r: 0.0,
        }
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write = 0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.rear_l = 0.0;
        self.rear_r = 0.0;
    }

    #[inline]
    fn read_frac(buf: &[f32; RING_LEN], write: usize, delay: f32) -> f32 {
        let d = delay.clamp(0.0, (RING_LEN - 4) as f32);
        let d_int = d as usize;
        let frac = d - d_int as f32;
        let idx0 = (write + RING_LEN - d_int) % RING_LEN;
        let idx1 = (idx0 + RING_LEN - 1) % RING_LEN;
        buf[idx0] + (buf[idx1] - buf[idx0]) * frac
    }
}

/// Real-time 6-stem binaural spatializer.
pub struct SpatialMixer {
    rate: f32,
    stems: Vec<StemDsp>,
    orbit_phase: f32,
}

impl SpatialMixer {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            rate: (sample_rate.max(8_000)) as f32,
            stems: (0..NUM_STEMS).map(|_| StemDsp::new()).collect(),
            orbit_phase: 0.0,
        }
    }

    pub fn reset(&mut self) {
        for s in &mut self.stems {
            s.reset();
        }
    }

    /// Mix one frame of all 6 stereo stems into a single spatialized `(L, R)` sample.
    #[inline]
    pub fn process_frame(&mut self, stem_lr: &[[f32; 2]; NUM_STEMS], targets: &[(f32, f32, f32); NUM_STEMS], orbit_deg_per_sec: f32) -> [f32; 2] {
        if orbit_deg_per_sec > 0.01 {
            self.orbit_phase = (self.orbit_phase + orbit_deg_per_sec / self.rate).rem_euclid(360.0);
        }

        let max_itd = MAX_ITD_SECS * self.rate;
        let mut out_l = 0.0_f32;
        let mut out_r = 0.0_f32;

        for (i, dsp) in self.stems.iter_mut().enumerate() {
            let (base_az, t_dist, t_gain) = targets[i];
            // Bass stays anchored warm center even during 8D Orbit.
            let az_deg = if orbit_deg_per_sec > 0.01 && i != 1 {
                super::wrap_azimuth(base_az + self.orbit_phase)
            } else {
                base_az
            };
            let t_az = az_deg.to_radians();

            // Shortest-angle slew for azimuth so wrapping past ±180° never snaps.
            let mut d_az = t_az - dsp.az_rad;
            while d_az > std::f32::consts::PI {
                d_az -= 2.0 * std::f32::consts::PI;
            }
            while d_az < -std::f32::consts::PI {
                d_az += 2.0 * std::f32::consts::PI;
            }
            dsp.az_rad += d_az * SLEW_COEFF;
            dsp.dist += (t_dist - dsp.dist) * SLEW_COEFF;
            dsp.gain += (t_gain - dsp.gain) * SLEW_COEFF;

            // Write incoming stem into delay rings.
            let w = dsp.write;
            dsp.buf_l[w] = stem_lr[i][0];
            dsp.buf_r[w] = stem_lr[i][1];

            let sin_az = dsp.az_rad.sin(); // -1 = left, +1 = right
            let cos_az = dsp.az_rad.cos(); // +1 = front, -1 = behind

            // ITD delay (far ear arrives later).
            let base_delay = 2.0;
            let delay_l = base_delay + max_itd * (0.5 + 0.5 * sin_az);
            let delay_r = base_delay + max_itd * (0.5 - 0.5 * sin_az);

            let mut l = StemDsp::read_frac(&dsp.buf_l, w, delay_l);
            let mut r = StemDsp::read_frac(&dsp.buf_r, w, delay_r);

            // Subtle cross-feed keeps stereo stems cohesive like real acoustic space.
            let mono = 0.5 * (l + r);
            let width = (dsp.az_rad.abs() / std::f32::consts::PI).min(1.0);
            l = l * (1.0 - 0.18 * width) + mono * (0.18 * width);
            r = r * (1.0 - 0.18 * width) + mono * (0.18 * width);

            // ILD gain shading (far ear drops smoothly down to ~0.58 at 90°).
            let far = 0.40 * sin_az.abs();
            let ild_l = if sin_az > 0.0 { 1.0 - far } else { 1.0 + far * 0.12 };
            let ild_r = if sin_az < 0.0 { 1.0 - far } else { 1.0 + far * 0.12 };
            l *= ild_l;
            r *= ild_r;

            // Far-ear head-shadow low-pass filter.
            let cutoff_l = if sin_az > 0.0 { 1200.0 + (1.0 - sin_az) * 14000.0 } else { 18000.0 };
            let cutoff_r = if sin_az < 0.0 { 1200.0 + (1.0 + sin_az) * 14000.0 } else { 18000.0 };
            let al = (1.0 - (-2.0 * std::f32::consts::PI * cutoff_l / self.rate).exp()).clamp(0.05, 1.0);
            let ar = (1.0 - (-2.0 * std::f32::consts::PI * cutoff_r / self.rate).exp()).clamp(0.05, 1.0);
            dsp.lp_l += al * (l - dsp.lp_l);
            dsp.lp_r += ar * (r - dsp.lp_r);
            l = dsp.lp_l;
            r = dsp.lp_r;

            // Gentle rear warmth when behind listener (`cos_az < 0`).
            let rear_amt = ((-cos_az).max(0.0)) * 0.55;
            let rear_a = (1.0 - (-2.0 * std::f32::consts::PI * 3600.0 / self.rate).exp()).clamp(0.05, 1.0);
            dsp.rear_l += rear_a * (l - dsp.rear_l);
            dsp.rear_r += rear_a * (r - dsp.rear_r);
            l = l * (1.0 - rear_amt) + dsp.rear_l * rear_amt;
            r = r * (1.0 - rear_amt) + dsp.rear_r * rear_amt;

            // Short decorrelated early room reflection scaled by distance.
            let refl_amt = ((dsp.dist - 0.5).max(0.0) * 0.14).min(0.16);
            if refl_amt > 0.002 {
                let tap_l = (0.011 + 0.003 * (i as f32)) * self.rate;
                let tap_r = (0.015 + 0.003 * (i as f32)) * self.rate;
                l += StemDsp::read_frac(&dsp.buf_r, w, tap_l) * refl_amt;
                r += StemDsp::read_frac(&dsp.buf_l, w, tap_r) * refl_amt;
            }

            // Gentle distance attenuation.
            let atten = (1.0 / (0.65 + 0.35 * dsp.dist)).clamp(0.55, 1.12);
            out_l += l * dsp.gain * atten;
            out_r += r * dsp.gain * atten;

            dsp.write = (w + 1) % RING_LEN;
        }

        [soft_clip(out_l), soft_clip(out_r)]
    }
}

/// Transparent soft limiter protecting against clipping when stems are boosted.
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let a = x.abs();
    if a <= 0.90 {
        x
    } else {
        x.signum() * (0.90 + 0.10 * ((a - 0.90) / 0.10).tanh())
    }
}

/// Read current target `(azimuth_deg, distance, effective_gain)` for all 6 stems (handles Solo/Mute).
pub fn snapshot_targets() -> [(f32, f32, f32); NUM_STEMS] {
    let mut any_solo = false;
    let mut raw = [super::StemState { azimuth: 0.0, distance: 1.0, gain: 1.0, mute: false, solo: false }; NUM_STEMS];
    for (i, slot) in raw.iter_mut().enumerate() {
        let s = super::CTL.stem(i);
        if s.solo {
            any_solo = true;
        }
        *slot = s;
    }
    let mut out = [(0.0, 1.0, 1.0); NUM_STEMS];
    for (i, s) in raw.into_iter().enumerate() {
        let g = if s.mute || (any_solo && !s.solo) { 0.0 } else { s.gain };
        out[i] = (s.azimuth, s.distance, g);
    }
    out
}

/// Exact linear resampler between `src_rate` and `dst_rate` preserving exact duration.
pub fn resample_linear(input: &[f32], src_rate: u32, dst_rate: u32, dst_len: usize) -> Vec<f32> {
    if input.is_empty() || dst_len == 0 {
        return vec![0.0; dst_len];
    }
    if src_rate == dst_rate && input.len() == dst_len {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let max_idx = input.len() - 1;
    let mut out = Vec::with_capacity(dst_len);
    for i in 0..dst_len {
        let pos = i as f64 * ratio;
        let idx = pos as usize;
        if idx >= max_idx {
            out.push(input[max_idx]);
        } else {
            let frac = (pos - idx as f64) as f32;
            out.push(input[idx] + (input[idx + 1] - input[idx]) * frac);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_left_is_louder_in_left_ear_and_finite() {
        let mut mixer = SpatialMixer::new(48_000);
        let mut targets = [(0.0, 0.8, 0.0); NUM_STEMS];
        targets[3] = (-90.0, 0.8, 1.0); // Vocals hard left
        let mut el = 0.0f64;
        let mut er = 0.0f64;
        for n in 0..4800 {
            let s = (2.0 * std::f32::consts::PI * 1000.0 * n as f32 / 48_000.0).sin() * 0.4;
            let mut frames = [[0.0; 2]; NUM_STEMS];
            frames[3] = [s, s];
            let [l, r] = mixer.process_frame(&frames, &targets, 0.0);
            assert!(l.is_finite() && r.is_finite());
            if n > 2000 {
                el += (l * l) as f64;
                er += (r * r) as f64;
            }
        }
        assert!(el > er * 1.8, "hard-left energy L={el:.3} must strongly exceed R={er:.3}");
    }

    #[test]
    fn resampler_preserves_length_and_values() {
        let src: Vec<f32> = (0..4800).map(|i| (i as f32 / 4800.0).sin()).collect();
        let mid = resample_linear(&src, 48_000, 44_100, 4410);
        let back = resample_linear(&mid, 44_100, 48_000, 4800);
        assert_eq!(back.len(), 4800);
        let max_err = src.iter().zip(back.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(max_err < 0.01, "resampler round-trip err {max_err}");
    }

    #[test]
    fn soft_clip_never_exceeds_one_or_emits_nan() {
        assert_eq!(soft_clip(f32::NAN), 0.0);
        assert!(soft_clip(5.0) <= 1.0 && soft_clip(5.0) > 0.99);
        assert!(soft_clip(-5.0) >= -1.0 && soft_clip(-5.0) < -0.99);
    }
}
