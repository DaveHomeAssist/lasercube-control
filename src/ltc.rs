//! T152: SMPTE linear timecode (LTC) from an audio input, off by default
//! (`--timecode ltc --audio-device <name>`).
//!
//! Three steps, each on its own thread boundary:
//!
//! 1. The `cpal` callback copies samples into a spare buffer, stamps it and
//!    offers it to a bounded queue. It takes no lock of ours and never waits. A
//!    full queue drops the block, which reads as a dropout.
//! 2. The decoder thread turns blocks into [`LtcFrame`]s through [`LtcSource`].
//! 3. It hands the frames to the timecode engine, which gates them
//!    ([`crate::chase`]). The engine lock is not held while audio is decoded, so
//!    the feeder and USB threads never wait for it.
//!
//! LTC picks cues. It never arms, never turns LASER ON and never writes
//! `SafetyConfig`.

use crate::events::EventSource;
use crate::server::AppState;
use crate::timecode::{clock_ms_f64, drive, Timecode, TimecodeFlags, TimecodeFps};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::Duration;
use timecode_tools::ltc::{LtcDecoder, ReadOptions, Samples};

/// The decoder thread wakes at least this often, so cues fire between blocks.
const POLL: Duration = Duration::from_millis(5);
/// Wait between attempts to open a missing or unplugged device.
const RETRY: Duration = Duration::from_secs(2);
/// Longest input delay believed.
const MAX_LATENCY: Duration = Duration::from_millis(500);
const QUEUE_BLOCKS: usize = 32;

/// Interleaved audio as captured.
#[derive(Clone, Debug, Default)]
pub struct LtcBlock {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    /// Samples per channel captured before this block, dropped ones included.
    pub first: u64,
    /// [`clock_ms_f64`] time of the first sample.
    pub at_ms: f64,
}

/// One LTC frame as read from the signal, before any gating.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LtcFrame {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub frames: u8,
    pub drop_frame: bool,
    /// When the frame ended: on the sample clock, and on ours.
    pub end_s: f64,
    pub end_ms: f64,
}

/// The seam in front of the LTC demodulator. Lock, jumps, rates, loss and the
/// clock are ours, so replacing the crate behind this is a local change.
pub trait LtcSource: Send {
    /// Every frame that ended inside `block`. A block that does not continue
    /// the one before it starts the decoder afresh.
    fn push(&mut self, block: &LtcBlock) -> Result<Vec<LtcFrame>, String>;
    /// The 1-based channel being read, if known.
    fn channel(&self) -> Option<u32>;
}

/// `timecode-tools` 0.1.0, used for demodulation and channel choice only. Its
/// own rate detection remembers the highest frame number it has seen for good, so
/// a 30 fps source (or one misread frame) keeps it from seeing 24 or 25 later.
/// [`RateFinder`] does that job instead.
#[derive(Default)]
pub struct TimecodeToolsLtc {
    channel: Option<u8>,
    decoder: Option<LtcDecoder>,
    /// Sample position where `decoder` started.
    base: u64,
}

impl TimecodeToolsLtc {
    /// `channel`: 1-based, or `None` for the first one that carries LTC.
    pub fn new(channel: Option<u8>) -> Self {
        Self { channel, ..Self::default() }
    }
}

impl LtcSource for TimecodeToolsLtc {
    fn push(&mut self, block: &LtcBlock) -> Result<Vec<LtcFrame>, String> {
        let same = self.decoder.as_ref().is_some_and(|d| {
            d.sample_rate() == block.sample_rate
                && d.channels() == block.channels
                && self.base + d.samples_decoded() == block.first
        });
        if !same {
            self.decoder = None;
            self.base = block.first;
        }
        let decoder = match &mut self.decoder {
            Some(d) => d,
            None => self.decoder.insert(
                LtcDecoder::new(block.sample_rate, block.channels, self.channel, ReadOptions::default())
                    .map_err(|e| e.to_string())?,
            ),
        };
        let found = decoder.push(Samples::F32(&block.samples), None).map_err(|e| e.to_string())?;
        let rate = f64::from(block.sample_rate);
        Ok(found
            .into_iter()
            .filter_map(|f| {
                // `sample_index` counts from 1 at the sample after the edge.
                let end = self.base + f.sample_index?.saturating_sub(1);
                Some(LtcFrame {
                    hours: f.label.hours,
                    minutes: f.label.minutes,
                    seconds: f.label.seconds,
                    frames: f.label.frames,
                    drop_frame: f.label.drop_frame,
                    end_s: end as f64 / rate,
                    end_ms: block.at_ms + (end as f64 - block.first as f64) * 1_000.0 / rate,
                })
            })
            .collect())
    }

    fn channel(&self) -> Option<u32> {
        self.decoder.as_ref().and_then(|d| d.active_channel())
    }
}

/// Works out 24, 25, 29.97 drop-frame or 30 from the labels. The bits only say
/// drop-frame or not. The frame number that comes before a new second is proof;
/// until one goes by, the measured frame length decides.
#[derive(Clone, Debug, Default)]
pub struct RateFinder {
    fixed: Option<TimecodeFps>,
    nominal: Option<u8>,
    prev: Option<LtcFrame>,
}

impl RateFinder {
    pub fn new(fixed: Option<TimecodeFps>) -> Self {
        Self { fixed, ..Self::default() }
    }

    /// `frame` as a label, with the frame before it if that one had to wait for
    /// the rate. Empty while the rate is unknown or the label can't exist.
    pub fn resolve(&mut self, frame: LtcFrame) -> Vec<(Timecode, LtcFrame)> {
        let label = |f: LtcFrame, fps| Timecode::checked(f.hours, f.minutes, f.seconds, f.frames, fps).map(|tc| (tc, f));
        let prev = self.prev.replace(frame);
        if let Some(fps) = self.fixed {
            return label(frame, fps).into_iter().collect();
        }
        if frame.drop_frame {
            self.nominal = None;
            return label(frame, TimecodeFps::Fps2997Drop).into_iter().collect();
        }
        let prev = prev.filter(|p| !p.drop_frame && frame.end_s - p.end_s < 0.5);
        if prev.is_none() {
            // A new start can be a new source.
            self.nominal = None;
        }
        let was_known = self.nominal.is_some();
        if let Some(p) = prev {
            let dt = (frame.end_s - p.end_s).max(1e-6);
            let second = |f: &LtcFrame| u32::from(f.hours) * 3_600 + u32::from(f.minutes) * 60 + u32::from(f.seconds);
            let same_second = second(&p) == second(&frame);
            let count = p.frames + 1;
            if frame.frames == 0 && second(&frame) == second(&p) + 1 && [24, 25, 30].contains(&count) && dt * f64::from(count) < 1.5 {
                self.nominal = Some(count);
            } else if same_second && frame.frames == count && self.nominal.is_none_or(|n| frame.frames >= n) {
                let off = |n: u8| (1.0 / dt / f64::from(n) - 1.0).abs();
                self.nominal = [24u8, 25, 30]
                    .into_iter()
                    .filter(|&n| n > frame.frames)
                    .min_by(|&a, &b| off(a).total_cmp(&off(b)));
            }
        }
        let fps = match self.nominal {
            Some(24) => TimecodeFps::Fps24,
            Some(25) => TimecodeFps::Fps25,
            Some(_) => TimecodeFps::Fps30,
            None => return Vec::new(),
        };
        let held = prev.filter(|_| !was_known).and_then(|p| label(p, fps));
        held.into_iter().chain(label(frame, fps)).collect()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ChannelChoice(pub Option<u8>);
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FpsChoice(pub Option<TimecodeFps>);

pub fn parse_channel(s: &str) -> Result<ChannelChoice, String> {
    if s == "auto" {
        return Ok(ChannelChoice(None));
    }
    match s.parse::<u8>() {
        Ok(n @ 1..=32) => Ok(ChannelChoice(Some(n))),
        _ => Err("use a channel from 1 to 32, or auto".into()),
    }
}

pub fn parse_fps(s: &str) -> Result<FpsChoice, String> {
    use TimecodeFps::*;
    if s == "auto" {
        return Ok(FpsChoice(None));
    }
    [Fps24, Fps25, Fps2997Drop, Fps30]
        .into_iter()
        .find(|f| f.name() == s)
        .map(|f| FpsChoice(Some(f)))
        .ok_or_else(|| "use auto, 24, 25, 29.97df or 30".into())
}

/// Decode blocks and drive the timecode engine until `stop` is set or the
/// sender is gone. `spare` takes the emptied buffers back to the callback.
pub fn run_decoder(
    state: &AppState,
    blocks: &Receiver<LtcBlock>,
    spare: Option<&SyncSender<Vec<f32>>>,
    source: &mut dyn LtcSource,
    stop: &AtomicBool,
) {
    let mut told: Option<String> = None;
    while !stop.load(Ordering::SeqCst) {
        match blocks.recv_timeout(POLL) {
            Ok(block) => {
                let frames = source.push(&block).unwrap_or_else(|e| {
                    if told.as_ref() != Some(&e) {
                        report(state, format!("LTC can't be read: {e}"));
                        told = Some(e);
                    }
                    Vec::new()
                });
                if let Some(spare) = spare {
                    let _ = spare.try_send(block.samples);
                }
                drive(state, true, |tc, now| tc.handle_ltc(&frames, now as u64));
            }
            Err(RecvTimeoutError::Timeout) => drive(state, true, |tc, now| tc.tick(now as u64)),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn report(state: &AppState, message: String) {
    log::warn!("{message}");
    state.inputs.lock().unwrap().timecode_last_loss = Some(message.clone());
    state.log_event(EventSource::Timecode, "timecode", message);
}

/// Listen for LTC on an audio input. Started only by `--timecode ltc`. A
/// missing or unplugged device is tried again every 2 s.
pub fn spawn_ltc_listener(
    state: Arc<AppState>,
    device: Option<String>,
    flags: TimecodeFlags,
) -> std::thread::JoinHandle<()> {
    {
        let mut tc = state.timecode.lock().unwrap();
        tc.enabled = true;
        tc.set_options(flags.chase);
        tc.set_ltc_fps(flags.ltc_fps);
    }
    {
        let mut inputs = state.inputs.lock().unwrap();
        inputs.timecode_enabled = true;
        inputs.timecode_source = Some(format!("ltc:{}", device.as_deref().unwrap_or("default input")));
    }
    std::thread::spawn(move || {
        let mut told: Option<String> = None;
        loop {
            let (tx, rx) = sync_channel(QUEUE_BLOCKS);
            let (spare_tx, spare_rx) = sync_channel(QUEUE_BLOCKS);
            for _ in 0..QUEUE_BLOCKS {
                let _ = spare_tx.try_send(Vec::with_capacity(16_384));
            }
            let stop = Arc::new(AtomicBool::new(false));
            match open_input(device.as_deref(), tx, spare_rx, stop.clone()) {
                Ok((_stream, name)) => {
                    told = None;
                    state.inputs.lock().unwrap().timecode_source = Some(format!("ltc:{name}"));
                    state.log_event(EventSource::Timecode, "timecode", format!("LTC listening: {name}"));
                    let mut source = TimecodeToolsLtc::new(flags.ltc_channel);
                    run_decoder(&state, &rx, Some(&spare_tx), &mut source, &stop);
                    report(&state, format!("LTC audio input stopped: {name}"));
                }
                // Said once, not every 2 s. Loss and the held cue are the feeder's.
                Err(e) if told.as_ref() != Some(&e) => {
                    report(&state, format!("LTC audio input not open: {e}"));
                    told = Some(e);
                }
                Err(_) => {}
            }
            std::thread::sleep(RETRY);
        }
    })
}

fn open_input(
    wanted: Option<&str>,
    tx: SyncSender<LtcBlock>,
    spare: Receiver<Vec<f32>>,
    stop: Arc<AtomicBool>,
) -> Result<(cpal::Stream, String), String> {
    let host = cpal::default_host();
    let device = match wanted {
        Some(wanted) => host
            .input_devices()
            .map_err(|e| format!("audio device enumeration failed: {e}"))?
            .find(|d| d.name().is_ok_and(|n| n.contains(wanted)))
            .ok_or_else(|| format!("audio input device matching '{wanted}' not found"))?,
        None => host.default_input_device().ok_or("no default audio input device available")?,
    };
    let name = device.name().unwrap_or_else(|_| "unknown".to_string());
    let supported = device.default_input_config().map_err(|e| format!("audio input config failed for '{name}': {e}"))?;
    let config: cpal::StreamConfig = supported.config();
    let capture = Capture::new(tx, spare, config.sample_rate.0, config.channels);
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => input_stream::<f32>(&device, &config, capture, stop),
        cpal::SampleFormat::I16 => input_stream::<i16>(&device, &config, capture, stop),
        cpal::SampleFormat::I32 => input_stream::<i32>(&device, &config, capture, stop),
        cpal::SampleFormat::U16 => input_stream::<u16>(&device, &config, capture, stop),
        other => return Err(format!("unsupported audio sample format: {other:?}")),
    }
    .map_err(|e| format!("failed to build audio input stream: {e}"))?;
    stream.play().map_err(|e| format!("failed to start audio input stream: {e}"))?;
    Ok((stream, name))
}

fn input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut capture: Capture,
    stop: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    device.build_input_stream(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let stamp = info.timestamp();
            // A driver that reports nonsense must not move the audio out of reach.
            let age = stamp.callback.duration_since(&stamp.capture).filter(|d| *d < MAX_LATENCY).unwrap_or_default();
            capture.take(data, clock_ms_f64() - age.as_secs_f64() * 1_000.0);
        },
        move |error| {
            log::warn!("LTC audio input: {error}");
            stop.store(true, Ordering::SeqCst);
        },
        None,
    )
}

/// The audio callback's side of the queue.
pub struct Capture {
    tx: SyncSender<LtcBlock>,
    spare: Receiver<Vec<f32>>,
    sample_rate: u32,
    channels: u16,
    next: u64,
    /// A buffer whose block found the queue full.
    unsent: Option<Vec<f32>>,
}

impl Capture {
    pub fn new(tx: SyncSender<LtcBlock>, spare: Receiver<Vec<f32>>, sample_rate: u32, channels: u16) -> Self {
        Self { tx, spare, sample_rate, channels, next: 0, unsent: None }
    }

    /// Copy one callback's samples into the queue. Never waits. Without a spare
    /// buffer or room in the queue the block is dropped, and counted, so the
    /// decoder sees the gap.
    pub fn take<T: Copy>(&mut self, data: &[T], at_ms: f64)
    where
        f32: cpal::FromSample<T>,
    {
        let first = self.next;
        self.next += data.len() as u64 / u64::from(self.channels.max(1));
        let Some(mut samples) = self.unsent.take().or_else(|| self.spare.try_recv().ok()) else { return };
        samples.clear();
        samples.extend(data.iter().map(|&s| <f32 as cpal::FromSample<T>>::from_sample_(s)));
        let block = LtcBlock { samples, sample_rate: self.sample_rate, channels: self.channels, first, at_ms };
        if let Err(TrySendError::Full(block)) = self.tx.try_send(block) {
            self.unsent = Some(block.samples);
        }
    }
}
