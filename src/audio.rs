//! v1.5 Audio-reactive input (`cpal`), off by default behind `--audio`.
//!
//! Safety invariants (T95 / T110):
//! - Audio produces a gain in `[0.0, 1.0]` applied under the operator master
//!   dimmer in `SafetyFilter::apply` (`brightness_cap * dmx_gain * midi_gain * audio_gain`).
//! - Audio can only dim, never brighten above the master dimmer, and a point
//!   dimmed to 0 stays blanked before colour balance.
//! - Silence (RMS below threshold for `SILENCE_HOLD_MS`, default 2 s) or a lost
//!   audio device drops `audio_gain` to `0.0` (dark).
//! - **Never arms, never turns LASER ON, never writes `SafetyConfig`.**

use crate::events::EventSource;
use crate::server::AppState;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

pub const FFT_SIZE: usize = 1024;
pub const HOP_SIZE: usize = 256;
pub const SILENCE_RMS_THRESHOLD: f32 = 0.002;
pub const SILENCE_HOLD_MS: u64 = 2_000;
const ONSET_HISTORY_MAX: usize = 1200; // ~6.4 s @ 48 kHz / 256 hop

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct AudioSnapshot {
    pub active: bool,
    pub silent: bool,
    pub gain: f32,
    pub sub_bass: f32,
    pub mid: f32,
    pub high: f32,
    pub onset_seq: u64,
    pub bpm: Option<f32>,
    pub bpm_confidence: f32,
}

/// Lock-free atomic telemetry published by the audio analysis thread.
#[derive(Clone)]
pub struct SharedAudio {
    active: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
    gain_bits: Arc<AtomicU32>,
    sub_bass_bits: Arc<AtomicU32>,
    mid_bits: Arc<AtomicU32>,
    high_bits: Arc<AtomicU32>,
    onset_seq: Arc<AtomicU64>,
    bpm_bits: Arc<AtomicU32>,
    bpm_conf_bits: Arc<AtomicU32>,
}

impl Default for SharedAudio {
    fn default() -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
            silent: Arc::new(AtomicBool::new(true)),
            gain_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            sub_bass_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            mid_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            high_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            onset_seq: Arc::new(AtomicU64::new(0)),
            bpm_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            bpm_conf_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
        }
    }
}

impl SharedAudio {
    pub fn publish(&self, snap: &AudioSnapshot) {
        self.active.store(snap.active, Ordering::Relaxed);
        self.silent.store(snap.silent, Ordering::Relaxed);
        self.gain_bits.store(snap.gain.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.sub_bass_bits.store(snap.sub_bass.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.mid_bits.store(snap.mid.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.high_bits.store(snap.high.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.onset_seq.store(snap.onset_seq, Ordering::Relaxed);
        let bpm_val = snap.bpm.filter(|b| b.is_finite() && *b > 0.0).unwrap_or(0.0);
        self.bpm_bits.store(bpm_val.to_bits(), Ordering::Relaxed);
        self.bpm_conf_bits.store(snap.bpm_confidence.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        let bpm_raw = f32::from_bits(self.bpm_bits.load(Ordering::Relaxed));
        AudioSnapshot {
            active: self.active.load(Ordering::Relaxed),
            silent: self.silent.load(Ordering::Relaxed),
            gain: f32::from_bits(self.gain_bits.load(Ordering::Relaxed)),
            sub_bass: f32::from_bits(self.sub_bass_bits.load(Ordering::Relaxed)),
            mid: f32::from_bits(self.mid_bits.load(Ordering::Relaxed)),
            high: f32::from_bits(self.high_bits.load(Ordering::Relaxed)),
            onset_seq: self.onset_seq.load(Ordering::Relaxed),
            bpm: if bpm_raw > 0.0 { Some(bpm_raw) } else { None },
            bpm_confidence: f32::from_bits(self.bpm_conf_bits.load(Ordering::Relaxed)),
        }
    }
}

/// Pure-Rust in-place radix-2 Cooley-Tukey FFT (power-of-two `re.len() == im.len()`).
fn fft_in_place(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert_eq!(n, im.len());
    debug_assert!(n.is_power_of_two());

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Butterfly stages.
    let mut len = 2;
    while len <= n {
        let half = len >> 1;
        let angle = -TAU / len as f32;
        let (w_sin, w_cos) = angle.sin_cos();
        for start in (0..n).step_by(len) {
            let mut wr = 1.0_f32;
            let mut wi = 0.0_f32;
            for k in 0..half {
                let u_r = re[start + k];
                let u_i = im[start + k];
                let t_r = wr * re[start + k + half] - wi * im[start + k + half];
                let t_i = wr * im[start + k + half] + wi * re[start + k + half];
                re[start + k] = u_r + t_r;
                im[start + k] = u_i + t_i;
                re[start + k + half] = u_r - t_r;
                im[start + k + half] = u_i - t_i;
                let next_wr = wr * w_cos - wi * w_sin;
                wi = wr * w_sin + wi * w_cos;
                wr = next_wr;
            }
        }
        len <<= 1;
    }
}

/// Deterministic DSP analyzer: 1024-pt Hann FFT, 256-sample hop, 3-band levels,
/// half-wave rectified spectral flux onset detection, autocorrelation BPM
/// estimation (80-180 BPM with octave folding toward 120-150), and silence
/// fail-dark gating.
pub struct AudioAnalyzer {
    sample_rate: f32,
    window: Vec<f32>,
    ring: Vec<f32>,
    ring_pos: usize,
    hop_accum: usize,
    re: Vec<f32>,
    im: Vec<f32>,
    prev_mag: Vec<f32>,
    flux_window: VecDeque<f32>,
    onset_env: VecDeque<f32>,
    hops_since_onset: u32,
    silent_ms: f32,
    gain: f32,
    sub_bass: f32,
    mid: f32,
    high: f32,
    onset_seq: u64,
    bpm: Option<f32>,
    bpm_confidence: f32,
    hops_processed: u64,
}

impl AudioAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let sr = (sample_rate.max(8_000)) as f32;
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (TAU * i as f32 / (FFT_SIZE - 1) as f32).cos()))
            .collect();
        Self {
            sample_rate: sr,
            window,
            ring: vec![0.0; FFT_SIZE],
            ring_pos: 0,
            hop_accum: 0,
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
            prev_mag: vec![0.0; FFT_SIZE / 2],
            flux_window: VecDeque::with_capacity(32),
            onset_env: VecDeque::with_capacity(ONSET_HISTORY_MAX + 1),
            hops_since_onset: 100,
            silent_ms: SILENCE_HOLD_MS as f32,
            gain: 0.0,
            sub_bass: 0.0,
            mid: 0.0,
            high: 0.0,
            onset_seq: 0,
            bpm: None,
            bpm_confidence: 0.0,
            hops_processed: 0,
        }
    }

    /// Feed interleaved audio samples (`channels >= 1`) and return the latest snapshot.
    pub fn push_interleaved(&mut self, samples: &[f32], channels: usize) -> AudioSnapshot {
        let ch = channels.max(1);
        for frame in samples.chunks(ch) {
            let mut sum = 0.0_f32;
            for &s in frame {
                if s.is_finite() {
                    sum += s;
                }
            }
            let mono = sum / frame.len() as f32;
            self.ring[self.ring_pos] = mono;
            self.ring_pos = (self.ring_pos + 1) % FFT_SIZE;
            self.hop_accum += 1;
            if self.hop_accum >= HOP_SIZE {
                self.hop_accum = 0;
                self.analyze_hop();
            }
        }
        self.snapshot()
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        AudioSnapshot {
            active: true,
            silent: self.silent_ms >= SILENCE_HOLD_MS as f32,
            gain: self.gain.clamp(0.0, 1.0),
            sub_bass: self.sub_bass.clamp(0.0, 1.0),
            mid: self.mid.clamp(0.0, 1.0),
            high: self.high.clamp(0.0, 1.0),
            onset_seq: self.onset_seq,
            bpm: self.bpm,
            bpm_confidence: self.bpm_confidence,
        }
    }

    fn analyze_hop(&mut self) {
        self.hops_processed += 1;
        let hop_ms = (HOP_SIZE as f32 / self.sample_rate) * 1000.0;

        // Fill windowed FFT buffer and compute RMS.
        let mut sq_sum = 0.0_f32;
        for i in 0..FFT_SIZE {
            let s = self.ring[(self.ring_pos + i) % FFT_SIZE];
            sq_sum += s * s;
            self.re[i] = s * self.window[i];
            self.im[i] = 0.0;
        }
        let rms = (sq_sum / FFT_SIZE as f32).sqrt();

        fft_in_place(&mut self.re, &mut self.im);

        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let half = FFT_SIZE / 2;
        let (mut sub_acc, mut sub_n) = (0.0_f32, 0u32);
        let (mut mid_acc, mut mid_n) = (0.0_f32, 0u32);
        let (mut hi_acc, mut hi_n) = (0.0_f32, 0u32);
        let mut flux = 0.0_f32;

        for k in 1..half {
            let mag = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() / (FFT_SIZE as f32 * 0.25);
            let log_mag = (1.0 + 10.0 * mag).ln();
            let diff = log_mag - self.prev_mag[k];
            if diff > 0.0 {
                flux += diff;
            }
            self.prev_mag[k] = log_mag;

            let hz = k as f32 * bin_hz;
            if (20.0..120.0).contains(&hz) {
                sub_acc += mag;
                sub_n += 1;
            } else if (120.0..2_000.0).contains(&hz) {
                mid_acc += mag;
                mid_n += 1;
            } else if (2_000.0..16_000.0).contains(&hz) {
                hi_acc += mag;
                hi_n += 1;
            }
        }

        let norm_band = |acc: f32, n: u32| -> f32 {
            if n == 0 {
                0.0
            } else {
                // Smooth peak response clamped into [0, 1].
                ((acc / (n as f32).sqrt()) * 1.5).clamp(0.0, 1.0)
            }
        };
        let raw_sub = norm_band(sub_acc, sub_n);
        let raw_mid = norm_band(mid_acc, mid_n);
        let raw_hi = norm_band(hi_acc, hi_n);

        self.sub_bass = self.sub_bass * 0.65 + raw_sub * 0.35;
        self.mid = self.mid * 0.65 + raw_mid * 0.35;
        self.high = self.high * 0.65 + raw_hi * 0.35;

        // Silence fail-dark gating.
        if rms < SILENCE_RMS_THRESHOLD {
            self.silent_ms = (self.silent_ms + hop_ms).min(SILENCE_HOLD_MS as f32 + 1_000.0);
            if self.silent_ms >= SILENCE_HOLD_MS as f32 {
                self.gain = 0.0;
            } else {
                // Short release ramp toward 0.0.
                self.gain = (self.gain * 0.90).max(0.0);
            }
        } else {
            self.silent_ms = 0.0;
            // Level-driven gain clamped strictly in [0.0, 1.0].
            let target = (rms * 3.5).clamp(0.0, 1.0);
            self.gain = if target > self.gain {
                self.gain * 0.35 + target * 0.65
            } else {
                self.gain * 0.85 + target * 0.15
            };
        }

        // Onset detection (adaptive median threshold + refractory period ~180 ms).
        self.flux_window.push_back(flux);
        if self.flux_window.len() > 21 {
            self.flux_window.pop_front();
        }
        let mut sorted: Vec<f32> = self.flux_window.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = sorted[sorted.len() / 2];
        let onset_strength = (flux - (median * 1.6 + 0.8)).max(0.0);

        self.hops_since_onset = self.hops_since_onset.saturating_add(1);
        let min_gap_hops = ((0.18 * self.sample_rate) / HOP_SIZE as f32).round() as u32;
        if onset_strength > 0.0 && rms >= SILENCE_RMS_THRESHOLD && self.hops_since_onset >= min_gap_hops {
            self.onset_seq += 1;
            self.hops_since_onset = 0;
        }

        self.onset_env.push_back(onset_strength);
        if self.onset_env.len() > ONSET_HISTORY_MAX {
            self.onset_env.pop_front();
        }

        // Re-estimate BPM every ~32 hops (~170 ms @ 48 kHz) once >= 3 s of envelope exists.
        if self.hops_processed.is_multiple_of(32) && self.onset_env.len() >= 300 {
            self.update_bpm();
        }
    }

    fn update_bpm(&mut self) {
        let hops_per_sec = self.sample_rate / HOP_SIZE as f32;
        let min_lag = ((60.0 / 180.0) * hops_per_sec).floor().max(1.0) as usize;
        let max_lag = ((60.0 / 80.0) * hops_per_sec).ceil() as usize;
        let n = self.onset_env.len();
        if max_lag >= n {
            return;
        }

        let env: Vec<f32> = self.onset_env.iter().copied().collect();
        let energy: f32 = env.iter().map(|v| v * v).sum();
        if energy <= 1e-6 {
            self.bpm = None;
            self.bpm_confidence = 0.0;
            return;
        }

        let mut best_lag = 0usize;
        let mut best_score = 0.0_f32;
        let mut sum_score = 0.0_f32;
        let mut count = 0u32;

        for lag in min_lag..=max_lag {
            let mut acc = 0.0_f32;
            for i in lag..n {
                acc += env[i] * env[i - lag];
            }
            let score = acc / (n - lag) as f32;
            sum_score += score;
            count += 1;
            if score > best_score {
                best_score = score;
                best_lag = lag;
            }
        }

        if best_lag == 0 || best_score <= 1e-6 {
            self.bpm = None;
            self.bpm_confidence = 0.0;
            return;
        }

        let mean = (sum_score / count.max(1) as f32).max(1e-6);
        let ratio = best_score / mean;
        let conf = ((ratio - 1.0) / 4.0).clamp(0.0, 1.0);
        let mut bpm = 60.0 * hops_per_sec / best_lag as f32;
        // Octave fold toward 120-150 BPM range.
        while bpm < 90.0 {
            bpm *= 2.0;
        }
        while bpm > 180.0 {
            bpm *= 0.5;
        }
        self.bpm = Some(bpm);
        self.bpm_confidence = conf;
    }
}

/// Apply an `AudioSnapshot` to `AppState`. Never arms, never turns LASER ON,
/// never modifies `SafetyConfig`.
pub fn apply_audio_snapshot(state: &AppState, snap: &AudioSnapshot) {
    state.safety.set_audio_gain(snap.gain);
    state.audio.publish(snap);
    let mut inp = state.inputs.lock().unwrap();
    if snap.active {
        inp.audio_enabled = true;
    }
    if !snap.silent && snap.gain > 0.0 {
        inp.audio_last_signal_ms = Some(crate::live::now_ms());
    } else if snap.silent {
        inp.audio_last_loss = Some("Audio silence (fail dark)".to_string());
    }
}

/// Spawn a synthetic percussive click-track audio generator at `bpm` (e.g.
/// `--audio --audio-device synthetic:140`) that feeds the real `AudioAnalyzer`
/// and `apply_audio_snapshot` path at 48 kHz without requiring a hardware mic.
/// Never arms, never brightens above the master dimmer.
pub fn spawn_synthetic_audio(state: Arc<AppState>, bpm: f32) -> std::thread::JoinHandle<()> {
    let bpm = if bpm.is_finite() { bpm.clamp(20.0, 300.0) } else { 140.0 };
    let source = format!("synthetic:{bpm:.0}");
    state.safety.set_audio_gain(0.0);
    {
        let mut inp = state.inputs.lock().unwrap();
        inp.audio_enabled = true;
        inp.audio_source = Some(source.clone());
    }
    state.log_event(
        EventSource::Audio,
        "audio",
        format!("Audio capture started: {source} (48000 Hz, 1 ch)"),
    );

    std::thread::spawn(move || {
        let sr = 48_000u32;
        let chunk_len = 1024usize;
        let beat_samples = (sr as f32 * 60.0 / bpm).round().max(1.0) as usize;
        let burst_len = (sr as f32 * 0.012) as usize;
        let mut analyzer = AudioAnalyzer::new(sr);
        let mut sample_idx = 0usize;
        let mut buf = vec![0.0_f32; chunk_len];
        let chunk_dur = std::time::Duration::from_secs_f64(chunk_len as f64 / sr as f64);

        loop {
            for s in &mut buf {
                let phase_in_beat = sample_idx % beat_samples;
                *s = if phase_in_beat < burst_len {
                    let env = 1.0 - (phase_in_beat as f32 / burst_len as f32);
                    let t = phase_in_beat as f32 / sr as f32;
                    env * (0.6 * (TAU * 90.0 * t).sin() + 0.4 * (TAU * 1_200.0 * t).sin())
                } else {
                    // Low-level steady bed so audio stays active between beats.
                    let t = sample_idx as f32 / sr as f32;
                    0.08 * (TAU * 60.0 * t).sin()
                };
                sample_idx = sample_idx.wrapping_add(1);
            }
            let snap = analyzer.push_interleaved(&buf, 1);
            apply_audio_snapshot(&state, &snap);
            std::thread::sleep(chunk_dur);
        }
    })
}

/// Open a `cpal` input stream (mic, virtual cable, or system loopback if
/// `device_name` matches an output device on supported platforms) and feed
/// `SharedSafety::set_audio_gain` in a background thread. Off by default.
/// Passing `device_name = Some("synthetic:<bpm>")` feeds the real T110 DSP
/// pipeline from a synthetic click track (for simulator stress testing).
pub fn spawn_audio_capture(
    state: Arc<AppState>,
    device_name: Option<String>,
) -> Result<std::thread::JoinHandle<()>, String> {
    if let Some(ref name) = device_name {
        if let Some(rest) = name.strip_prefix("synthetic:") {
            let bpm: f32 = rest
                .parse()
                .map_err(|_| format!("invalid synthetic audio BPM '{rest}' (expected e.g. synthetic:140)"))?;
            return Ok(spawn_synthetic_audio(state, bpm));
        }
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

    let handle = std::thread::spawn(move || {
        struct OpenedStream {
            _stream: cpal::Stream,
            sample_rate: u32,
            channels: usize,
            rx: std::sync::mpsc::Receiver<Vec<f32>>,
        }
        let setup = || -> Result<OpenedStream, String> {
            let host = cpal::default_host();
            let device = match &device_name {
                Some(wanted) => host
                    .input_devices()
                    .map_err(|e| format!("audio device enumeration failed: {e}"))?
                    .find(|d| d.name().map(|n| n.contains(wanted)).unwrap_or(false))
                    .ok_or_else(|| format!("audio input device matching '{wanted}' not found"))?,
                None => host
                    .default_input_device()
                    .ok_or_else(|| "no default audio input device available".to_string())?,
            };
            let resolved_name = device.name().unwrap_or_else(|_| "unknown".to_string());
            let supported = device
                .default_input_config()
                .map_err(|e| format!("audio input config failed for '{resolved_name}': {e}"))?;
            let sample_rate = supported.sample_rate().0;
            let channels = supported.channels() as usize;
            let stream_cfg: cpal::StreamConfig = supported.clone().into();

            // Start dark until audio arrives.
            state.safety.set_audio_gain(0.0);
            {
                let mut inp = state.inputs.lock().unwrap();
                inp.audio_enabled = true;
                inp.audio_source = Some(resolved_name.clone());
            }
            state.log_event(
                EventSource::Audio,
                "audio",
                format!("Audio capture started: {resolved_name} ({sample_rate} Hz, {channels} ch)"),
            );

            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<f32>>(64);
            let err_state = state.clone();
            let err_fn = move |err: cpal::StreamError| {
                err_state.safety.set_audio_gain(0.0);
                let msg = format!("AUDIO LOST (fail dark): {err}");
                err_state.inputs.lock().unwrap().audio_last_loss = Some(msg.clone());
                log::warn!("{msg}");
                err_state.log_event(EventSource::Audio, "audio", msg);
            };

            let stream = match supported.sample_format() {
                cpal::SampleFormat::F32 => {
                    let tx_c = tx.clone();
                    device.build_input_stream(
                        &stream_cfg,
                        move |data: &[f32], _| {
                            let _ = tx_c.try_send(data.to_vec());
                        },
                        err_fn,
                        None,
                    )
                }
                cpal::SampleFormat::I16 => {
                    let tx_c = tx.clone();
                    device.build_input_stream(
                        &stream_cfg,
                        move |data: &[i16], _| {
                            let f: Vec<f32> = data.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
                            let _ = tx_c.try_send(f);
                        },
                        err_fn,
                        None,
                    )
                }
                cpal::SampleFormat::U16 => {
                    let tx_c = tx.clone();
                    device.build_input_stream(
                        &stream_cfg,
                        move |data: &[u16], _| {
                            let f: Vec<f32> = data
                                .iter()
                                .map(|&s| (s as f32 / u16::MAX as f32) * 2.0 - 1.0)
                                .collect();
                            let _ = tx_c.try_send(f);
                        },
                        err_fn,
                        None,
                    )
                }
                other => return Err(format!("unsupported audio sample format: {other:?}")),
            }
            .map_err(|e| format!("failed to build audio input stream: {e}"))?;

            stream
                .play()
                .map_err(|e| format!("failed to start audio input stream: {e}"))?;
            Ok(OpenedStream {
                _stream: stream,
                sample_rate,
                channels,
                rx,
            })
        };

        let opened = match setup() {
            Ok(v) => {
                let _ = ready_tx.send(Ok(()));
                v
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };

        let mut analyzer = AudioAnalyzer::new(opened.sample_rate);
        while let Ok(buf) = opened.rx.recv() {
            let snap = analyzer.push_interleaved(&buf, opened.channels);
            apply_audio_snapshot(&state, &snap);
        }
        state.safety.set_audio_gain(0.0);
    });

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("audio capture thread exited unexpectedly".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{ChannelBalance, ColorBalance, OutputState, SafetyFilter};
    use laser_dac::LaserPoint;

    fn sine_wave(freq_hz: f32, amp: f32, sample_rate: u32, secs: f32) -> Vec<f32> {
        let n = (sample_rate as f32 * secs) as usize;
        (0..n)
            .map(|i| amp * (TAU * freq_hz * i as f32 / sample_rate as f32).sin())
            .collect()
    }

    #[test]
    fn sine_bursts_drive_band_levels_and_gain_under_master_dimmer() {
        let sr = 48_000;
        let mut analyzer = AudioAnalyzer::new(sr);

        // 80 Hz sub-bass sine burst -> sub_bass dominates and gain rises into (0, 1].
        let sub_buf = sine_wave(80.0, 0.5, sr, 0.35);
        let sub_snap = analyzer.push_interleaved(&sub_buf, 1);
        assert!(!sub_snap.silent);
        assert!(sub_snap.gain > 0.2 && sub_snap.gain <= 1.0, "gain={}", sub_snap.gain);
        assert!(
            sub_snap.sub_bass > sub_snap.mid && sub_snap.sub_bass > sub_snap.high,
            "expected sub_bass > mid/high: {sub_snap:?}"
        );

        // 1000 Hz mid sine burst -> mid dominates.
        let mut mid_analyzer = AudioAnalyzer::new(sr);
        let mid_buf = sine_wave(1_000.0, 0.5, sr, 0.35);
        let mid_snap = mid_analyzer.push_interleaved(&mid_buf, 1);
        assert!(
            mid_snap.mid > mid_snap.sub_bass && mid_snap.mid > mid_snap.high,
            "expected mid > sub_bass/high: {mid_snap:?}"
        );

        // Safety invariant: even at gain = 1.0, SafetyFilter never exceeds master dimmer (20%).
        let state = AppState::new(false, 0);
        state.safety.set_dimmer(0.20);
        state.safety.set_output_state(OutputState::LaserOn);
        state.safety.set_audio_gain(1.0);

        let mut filter = SafetyFilter::new(state.safety.clone());
        let mut pts = vec![LaserPoint::new(0.0, 0.0, 65535, 65535, 65535, 65535)];
        filter.apply(&mut pts, 25_000);
        let max_allowed = (65535.0_f32 * 0.20).round() as u16;
        assert_eq!(pts[0].intensity, max_allowed);

        // When audio_gain == 0.0, even with colour-balance min=0.20, point stays blanked (0).
        let mut cfg = state.safety.config();
        cfg.color_balance = ColorBalance {
            r: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
            g: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
            b: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
        };
        state.safety.set_config(cfg);
        state.safety.set_audio_gain(0.0);
        let mut pts_dark = vec![LaserPoint::new(0.1, 0.0, 65535, 65535, 65535, 65535)];
        filter.apply(&mut pts_dark, 25_000);
        assert_eq!(pts_dark[0].intensity, 0);
        assert_eq!((pts_dark[0].r, pts_dark[0].g, pts_dark[0].b), (0, 0, 0));
    }

    #[test]
    fn silence_goes_dark_after_hold() {
        let sr = 48_000;
        let mut analyzer = AudioAnalyzer::new(sr);

        let loud = sine_wave(100.0, 0.6, sr, 0.3);
        let s1 = analyzer.push_interleaved(&loud, 1);
        assert!(s1.gain > 0.3);
        assert!(!s1.silent);

        // 2.5 s of silence (> 2.0 s hold) drops gain to 0.0 and marks silent.
        let silence = vec![0.0_f32; (sr as f32 * 2.5) as usize];
        let s2 = analyzer.push_interleaved(&silence, 1);
        assert!(s2.silent);
        assert_eq!(s2.gain, 0.0);
    }

    #[test]
    fn clicks_at_140_bpm_detect_onsets_and_bpm() {
        let sr = 48_000;
        let mut analyzer = AudioAnalyzer::new(sr);
        let total_secs = 6.5_f32;
        let total_samples = (sr as f32 * total_secs) as usize;
        let mut buf = vec![0.0_f32; total_samples];

        // Place short 12 ms percussive bursts every 60 / 140 s (~20,571 samples).
        let beat_samples = (sr as f32 * 60.0 / 140.0) as usize;
        let burst_len = (sr as f32 * 0.012) as usize;
        let mut pos = sr as usize / 4;
        while pos + burst_len < total_samples {
            for i in 0..burst_len {
                let env = 1.0 - (i as f32 / burst_len as f32);
                let t = i as f32 / sr as f32;
                buf[pos + i] = env * (0.6 * (TAU * 90.0 * t).sin() + 0.4 * (TAU * 1_200.0 * t).sin());
            }
            pos += beat_samples;
        }

        let snap = analyzer.push_interleaved(&buf, 1);
        assert!(
            snap.onset_seq >= 10,
            "expected >= 10 onsets in 6.5 s at 140 BPM, got {}",
            snap.onset_seq
        );
        let bpm = snap.bpm.expect("expected BPM lock on 140 BPM click track");
        assert!(
            (bpm - 140.0).abs() <= 4.0,
            "expected ~140 BPM, got {bpm} (conf={})",
            snap.bpm_confidence
        );
        assert!(snap.bpm_confidence > 0.25);
    }

    #[test]
    fn audio_never_arms_or_modifies_safety_config() {
        let state = AppState::new(false, 0);
        let cfg_before = state.safety.config();
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        let mut analyzer = AudioAnalyzer::new(48_000);
        let loud = sine_wave(100.0, 0.9, 48_000, 0.5);
        let snap = analyzer.push_interleaved(&loud, 1);
        apply_audio_snapshot(&state, &snap);

        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert_eq!(state.safety.config(), cfg_before);
        assert!(state.safety.audio_gain() <= 1.0);
    }
}
