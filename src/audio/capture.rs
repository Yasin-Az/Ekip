use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig, SupportedStreamConfig};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rubato::{
    FftFixedOut, Resampler, SincFixedOut, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::audio::codec::{FRAME_SAMPLES, SAMPLE_RATE_HZ};

const RING_CAPACITY_SAMPLES: usize = SAMPLE_RATE_HZ; // 1 second mono buffer

pub struct CaptureStreamHandle {
    pub _stream: Stream,
    pub sample_rate: u32,
    pub consumer: HeapCons<f32>,
    pub error_flag: Arc<AtomicBool>,
}

pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.input_devices() else {
        return Vec::new();
    };
    devs.filter_map(|d| d.name().ok()).collect()
}

pub fn open_capture_stream(preferred_name: Option<&str>) -> Result<CaptureStreamHandle> {
    let host = cpal::default_host();
    let device = select_input_device(&host, preferred_name)?;
    let default_cfg = device
        .default_input_config()
        .context("query default input config")?;

    // Prefer native 48 kHz F32 if device supports it to avoid unnecessary resampling.
    let preferred_cfg = find_preferred_48k_input(&device, &default_cfg);
    let candidates: Vec<SupportedStreamConfig> = if let Some(pref) = preferred_cfg {
        vec![pref, default_cfg]
    } else {
        vec![default_cfg]
    };

    let mut last_err = None;
    for supported in candidates {
        match try_open_capture_with_config(&device, supported) {
            Ok(h) => return Ok(h),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("failed to open input audio stream")))
}

fn find_preferred_48k_input(
    device: &Device,
    default_cfg: &SupportedStreamConfig,
) -> Option<SupportedStreamConfig> {
    if default_cfg.sample_rate().0 == SAMPLE_RATE_HZ as u32 {
        return None;
    }
    let target_rate = cpal::SampleRate(SAMPLE_RATE_HZ as u32);
    let Ok(ranges) = device.supported_input_configs() else {
        return None;
    };
    let mut best: Option<SupportedStreamConfig> = None;
    for range in ranges {
        if range.min_sample_rate() <= target_rate && range.max_sample_rate() >= target_rate {
            if let Some(cfg) = range.try_with_sample_rate(target_rate) {
                let is_better = match (&best, cfg.sample_format()) {
                    (None, _) => true,
                    (Some(cur), SampleFormat::F32) if cur.sample_format() != SampleFormat::F32 => {
                        true
                    }
                    (Some(cur), fmt)
                        if cur.sample_format() == fmt
                            && cfg.channels() <= 2
                            && cur.channels() > 2 =>
                    {
                        true
                    }
                    _ => false,
                };
                if is_better {
                    best = Some(cfg);
                }
            }
        }
    }
    best
}

fn try_open_capture_with_config(
    device: &Device,
    supported: SupportedStreamConfig,
) -> Result<CaptureStreamHandle> {
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let channels = config.channels.max(1) as usize;
    let sample_rate = config.sample_rate.0;

    let rb = HeapRb::<f32>::new(RING_CAPACITY_SAMPLES);
    let (mut producer, consumer) = rb.split();
    let error_flag = Arc::new(AtomicBool::new(false));
    let err_cb_flag = error_flag.clone();

    let err_fn = move |_err| {
        err_cb_flag.store(true, Ordering::Release);
    };

    // Real-time cpal callback: strictly lock-free ringbuf pushes + zero-allocation downmixer.
    let stream = match sample_format {
        SampleFormat::F32 => {
            let mut downmixer = ChannelDownmixer::new(channels);
            device.build_input_stream(
                &config,
                move |data: &[f32], _| {
                    push_downmixed_f32(data, channels, &mut downmixer, &mut producer);
                },
                err_fn,
                None,
            )?
        }
        SampleFormat::I16 => {
            let mut downmixer = ChannelDownmixer::new(channels);
            device.build_input_stream(
                &config,
                move |data: &[i16], _| {
                    push_downmixed_i16(data, channels, &mut downmixer, &mut producer);
                },
                err_fn,
                None,
            )?
        }
        SampleFormat::U16 => {
            let mut downmixer = ChannelDownmixer::new(channels);
            device.build_input_stream(
                &config,
                move |data: &[u16], _| {
                    push_downmixed_u16(data, channels, &mut downmixer, &mut producer);
                },
                err_fn,
                None,
            )?
        }
        other => {
            return Err(anyhow!("unsupported input sample format: {other:?}"));
        }
    };

    stream.play().context("start capture stream")?;
    Ok(CaptureStreamHandle {
        _stream: stream,
        sample_rate,
        consumer,
        error_flag,
    })
}

fn select_input_device(host: &cpal::Host, preferred_name: Option<&str>) -> Result<Device> {
    if let Some(name) = preferred_name {
        if let Ok(mut devs) = host.input_devices() {
            if let Some(found) = devs.find(|d| d.name().ok().as_deref() == Some(name)) {
                return Ok(found);
            }
        }
    }
    host.default_input_device()
        .context("no default input audio device available")
}

const MAX_TRACKED_CHANNELS: usize = 16;
/// Slow per-channel abs-amplitude EMA (~42 ms time constant at 48 kHz).
const CH_EMA_ALPHA: f32 = 0.0005;
/// Channel is considered silent if its smoothed amplitude is below 2% of the loudest channel.
const CH_SILENT_RATIO: f32 = 0.02;
/// Minimum smoothed peak amplitude (~-80 dBFS) required before adapting compensation.
const CH_ACTIVE_FLOOR: f32 = 1e-4;
/// Smooth compensation slew rates (slower upward to avoid clicks/overshoot, faster downward to prevent clipping).
const CH_COMP_UP_ALPHA: f32 = 0.001;
const CH_COMP_DOWN_ALPHA: f32 = 0.005;

/// Lock-free, zero-allocation per-channel energy tracker that recovers `-6 dB` / `-12 dB`
/// downmix loss when a stereo/multi-channel mic only carries signal on a subset of channels.
struct ChannelDownmixer {
    channels: usize,
    ema: [f32; MAX_TRACKED_CHANNELS],
    target_comp: f32,
    gain_comp: f32,
    frames_until_eval: u32,
}

impl ChannelDownmixer {
    #[inline]
    fn new(channels: usize) -> Self {
        Self {
            channels,
            ema: [0.0; MAX_TRACKED_CHANNELS],
            target_comp: 1.0,
            gain_comp: 1.0,
            frames_until_eval: 0,
        }
    }

    #[inline]
    fn next_gain_comp(&mut self) -> f32 {
        if self.channels < 2 || self.channels > MAX_TRACKED_CHANNELS {
            return 1.0;
        }
        if self.frames_until_eval == 0 {
            self.frames_until_eval = 31;
            let mut max_ema = 0.0_f32;
            for c in 0..self.channels {
                if self.ema[c] > max_ema {
                    max_ema = self.ema[c];
                }
            }
            if max_ema >= CH_ACTIVE_FLOOR {
                let thresh = max_ema * CH_SILENT_RATIO;
                let mut active = 0usize;
                for c in 0..self.channels {
                    if self.ema[c] >= thresh {
                        active += 1;
                    }
                }
                if active >= 1 {
                    self.target_comp = (self.channels as f32) / (active as f32);
                }
            }
        } else {
            self.frames_until_eval -= 1;
        }
        let alpha = if self.target_comp > self.gain_comp {
            CH_COMP_UP_ALPHA
        } else {
            CH_COMP_DOWN_ALPHA
        };
        self.gain_comp += alpha * (self.target_comp - self.gain_comp);
        if (self.target_comp - self.gain_comp).abs() < 1e-4 {
            self.gain_comp = self.target_comp;
        }
        self.gain_comp
    }

    #[inline]
    fn observe_sample(&mut self, ch: usize, sample: f32) {
        if ch < MAX_TRACKED_CHANNELS {
            let a = if sample.is_finite() { sample.abs() } else { 0.0 };
            self.ema[ch] += CH_EMA_ALPHA * (a - self.ema[ch]);
        }
    }
}

#[inline]
fn push_downmixed_f32(
    data: &[f32],
    channels: usize,
    downmixer: &mut ChannelDownmixer,
    prod: &mut HeapProd<f32>,
) {
    if channels == 1 {
        let _ = prod.push_slice(data);
        return;
    }
    if channels == 2 {
        for frame in data.chunks_exact(2) {
            let s0 = frame[0];
            let s1 = frame[1];
            downmixer.observe_sample(0, s0);
            downmixer.observe_sample(1, s1);
            let comp = downmixer.next_gain_comp();
            let _ = prod.try_push(((s0 + s1) * 0.5 * comp).clamp(-1.0, 1.0));
        }
        return;
    }
    let inv = 1.0 / (channels as f32);
    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0_f32;
        for (c, &s) in frame.iter().enumerate() {
            downmixer.observe_sample(c, s);
            sum += s;
        }
        let comp = downmixer.next_gain_comp();
        let _ = prod.try_push((sum * inv * comp).clamp(-1.0, 1.0));
    }
}

#[inline]
fn push_downmixed_i16(
    data: &[i16],
    channels: usize,
    downmixer: &mut ChannelDownmixer,
    prod: &mut HeapProd<f32>,
) {
    if channels == 1 {
        for &s in data {
            let _ = prod.try_push((s as f32) / 32768.0);
        }
        return;
    }
    if channels == 2 {
        let scale = 1.0 / 32768.0;
        for frame in data.chunks_exact(2) {
            let s0 = (frame[0] as f32) * scale;
            let s1 = (frame[1] as f32) * scale;
            downmixer.observe_sample(0, s0);
            downmixer.observe_sample(1, s1);
            let comp = downmixer.next_gain_comp();
            let _ = prod.try_push(((s0 + s1) * 0.5 * comp).clamp(-1.0, 1.0));
        }
        return;
    }
    let scale = 1.0 / 32768.0;
    let inv = 1.0 / (channels as f32);
    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0_f32;
        for (c, &s) in frame.iter().enumerate() {
            let sf = (s as f32) * scale;
            downmixer.observe_sample(c, sf);
            sum += sf;
        }
        let comp = downmixer.next_gain_comp();
        let _ = prod.try_push((sum * inv * comp).clamp(-1.0, 1.0));
    }
}

#[inline]
fn push_downmixed_u16(
    data: &[u16],
    channels: usize,
    downmixer: &mut ChannelDownmixer,
    prod: &mut HeapProd<f32>,
) {
    if channels == 1 {
        for &s in data {
            let _ = prod.try_push(((s as f32) - 32768.0) / 32768.0);
        }
        return;
    }
    let scale = 1.0 / 32768.0;
    let inv = 1.0 / (channels as f32);
    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0_f32;
        for (c, &s) in frame.iter().enumerate() {
            let sf = ((s as f32) - 32768.0) * scale;
            downmixer.observe_sample(c, sf);
            sum += sf;
        }
        let comp = downmixer.next_gain_comp();
        let _ = prod.try_push((sum * inv * comp).clamp(-1.0, 1.0));
    }
}

enum CaptureBackendResampler {
    Fft(FftFixedOut<f32>),
    Sinc(SincFixedOut<f32>),
}

impl CaptureBackendResampler {
    fn input_frames_next(&self) -> usize {
        match self {
            Self::Fft(r) => r.input_frames_next(),
            Self::Sinc(r) => r.input_frames_next(),
        }
    }

    fn process_into_buffer(
        &mut self,
        wave_in: &[Vec<f32>],
        wave_out: &mut [Vec<f32>],
    ) -> Result<(usize, usize)> {
        match self {
            Self::Fft(r) => r
                .process_into_buffer(wave_in, wave_out, None)
                .map_err(|e| anyhow!("{e}")),
            Self::Sinc(r) => r
                .process_into_buffer(wave_in, wave_out, None)
                .map_err(|e| anyhow!("{e}")),
        }
    }
}

/// Persistent anti-aliased FFT / Sinc resampler converting OS capture rates (e.g. 44.1 kHz)
/// cleanly into 48 kHz mono 960-sample frames outside the real-time cpal callback.
pub struct CaptureResampler {
    src_rate: u32,
    resampler: Option<CaptureBackendResampler>,
    staging: Vec<f32>,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
}

impl CaptureResampler {
    pub fn new(src_rate: u32) -> Result<Self> {
        let resampler = if src_rate == SAMPLE_RATE_HZ as u32 {
            None
        } else if (src_rate as usize) % 100 == 0 {
            let fft = FftFixedOut::<f32>::new(src_rate as usize, SAMPLE_RATE_HZ, FRAME_SAMPLES, 2, 1)
                .context("construct capture FftFixedOut resampler")?;
            Some(CaptureBackendResampler::Fft(fft))
        } else {
            let ratio = SAMPLE_RATE_HZ as f64 / src_rate as f64;
            let params = SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: 0.95,
                oversampling_factor: 128,
                interpolation: SincInterpolationType::Cubic,
                window: WindowFunction::BlackmanHarris2,
            };
            let sinc = SincFixedOut::<f32>::new(ratio, 1.05, params, FRAME_SAMPLES, 1)
                .context("construct capture SincFixedOut resampler")?;
            Some(CaptureBackendResampler::Sinc(sinc))
        };
        Ok(Self {
            src_rate,
            resampler,
            staging: Vec::with_capacity(4096),
            in_buf: vec![Vec::with_capacity(4096)],
            out_buf: vec![vec![0.0; FRAME_SAMPLES]],
        })
    }

    /// Drains samples from `consumer` and fills `out_960` once an exact 20 ms (960 samples at 48kHz) frame is ready.
    pub fn pull_frame(
        &mut self,
        consumer: &mut HeapCons<f32>,
        out_960: &mut [f32; FRAME_SAMPLES],
    ) -> bool {
        let mut tmp = [0.0_f32; 1024];
        loop {
            let n = consumer.pop_slice(&mut tmp);
            if n == 0 {
                break;
            }
            self.staging.extend_from_slice(&tmp[..n]);
            let max_backlog = (self.src_rate as usize / 5).max(FRAME_SAMPLES * 4);
            if self.staging.len() > max_backlog {
                let drop_n = self.staging.len() - max_backlog;
                self.staging.drain(..drop_n);
            }
        }

        match &mut self.resampler {
            None => {
                if self.staging.len() < FRAME_SAMPLES {
                    return false;
                }
                out_960.copy_from_slice(&self.staging[..FRAME_SAMPLES]);
                self.staging.drain(..FRAME_SAMPLES);
                true
            }
            Some(rs) => {
                let needed = rs.input_frames_next();
                if self.staging.len() < needed {
                    return false;
                }
                self.in_buf[0].clear();
                self.in_buf[0].extend_from_slice(&self.staging[..needed]);
                self.staging.drain(..needed);
                if self.out_buf[0].len() != FRAME_SAMPLES {
                    self.out_buf[0].resize(FRAME_SAMPLES, 0.0);
                }
                match rs.process_into_buffer(&self.in_buf, &mut self.out_buf) {
                    Ok((_, out_len)) if out_len == FRAME_SAMPLES => {
                        out_960.copy_from_slice(&self.out_buf[0][..FRAME_SAMPLES]);
                        true
                    }
                    _ => false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_downmix_and_fft_44100_to_48000() {
        let rb = HeapRb::<f32>::new(8192);
        let (mut prod, mut cons) = rb.split();
        let stereo = [0.6_f32, -0.2_f32, 0.4_f32, 0.4_f32];
        let mut dm = ChannelDownmixer::new(2);
        push_downmixed_f32(&stereo, 2, &mut dm, &mut prod);
        let mut mono = [0.0_f32; 2];
        assert_eq!(cons.pop_slice(&mut mono), 2);
        assert!((mono[0] - 0.2).abs() < 1e-6);
        assert!((mono[1] - 0.4).abs() < 1e-6);

        let rb2 = HeapRb::<f32>::new(16384);
        let (mut p2, mut c2) = rb2.split();
        let mut rs = CaptureResampler::new(44_100).unwrap();
        let samples_44k: Vec<f32> = (0..4410)
            .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44100.0).sin())
            .collect();
        p2.push_slice(&samples_44k);

        let mut out_frames = 0;
        let mut out = [0.0_f32; FRAME_SAMPLES];
        while rs.pull_frame(&mut c2, &mut out) {
            assert!(out.iter().all(|x| x.is_finite()));
            out_frames += 1;
        }
        assert!(out_frames >= 4);
    }

    #[test]
    fn single_active_channel_stereo_downmix_recovers_6db_and_dual_mono_stays_unity() {
        // 1) Active left channel, dead right channel -> must recover full amplitude (no -6 dB drop)
        let frames = 12_000usize; // 250 ms at 48 kHz
        let mut one_sided = Vec::with_capacity(frames * 2);
        let mut peak_in = 0.0_f32;
        for i in 0..frames {
            let l = 0.20 * (2.0 * std::f32::consts::PI * 400.0 * i as f32 / 48_000.0).sin();
            if i >= frames - 960 {
                peak_in = peak_in.max(l.abs());
            }
            one_sided.push(l);
            one_sided.push(0.0);
        }
        let rb = HeapRb::<f32>::new(frames + 16);
        let (mut prod, mut cons) = rb.split();
        let mut dm = ChannelDownmixer::new(2);
        push_downmixed_f32(&one_sided, 2, &mut dm, &mut prod);
        let mut out = vec![0.0_f32; frames];
        assert_eq!(cons.pop_slice(&mut out), frames);
        let peak_out = out[frames - 960..]
            .iter()
            .fold(0.0_f32, |acc, &x| acc.max(x.abs()));
        assert!(
            (peak_out - peak_in).abs() < 0.015,
            "single-active stereo mic lost gain: in={peak_in:.4}, out={peak_out:.4}"
        );

        // 2) Dual-mono stereo (L == R) -> must preserve unity loudness (no +6 dB boost / clipping)
        let mut dual = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = 0.20 * (2.0 * std::f32::consts::PI * 400.0 * i as f32 / 48_000.0).sin();
            dual.push(s);
            dual.push(s);
        }
        let rb2 = HeapRb::<f32>::new(frames + 16);
        let (mut p2, mut c2) = rb2.split();
        let mut dm2 = ChannelDownmixer::new(2);
        push_downmixed_f32(&dual, 2, &mut dm2, &mut p2);
        let mut out2 = vec![0.0_f32; frames];
        assert_eq!(c2.pop_slice(&mut out2), frames);
        let peak_dual = out2[frames - 960..]
            .iter()
            .fold(0.0_f32, |acc, &x| acc.max(x.abs()));
        assert!(
            (peak_dual - peak_in).abs() < 0.01,
            "dual-mono stereo changed loudness: in={peak_in:.4}, out={peak_dual:.4}"
        );
    }
}
