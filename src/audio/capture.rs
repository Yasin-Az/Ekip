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

    // Real-time cpal callback: strictly lock-free ringbuf pushes only.
    let stream = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _| {
                push_downmixed_f32(data, channels, &mut producer);
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _| {
                push_downmixed_i16(data, channels, &mut producer);
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _| {
                push_downmixed_u16(data, channels, &mut producer);
            },
            err_fn,
            None,
        )?,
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

#[inline]
fn push_downmixed_f32(data: &[f32], channels: usize, prod: &mut HeapProd<f32>) {
    if channels == 1 {
        let _ = prod.push_slice(data);
        return;
    }
    if channels == 2 {
        for frame in data.chunks_exact(2) {
            let _ = prod.try_push((frame[0] + frame[1]) * 0.5);
        }
        return;
    }
    let inv = 1.0 / (channels as f32);
    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0_f32;
        for &s in frame {
            sum += s;
        }
        let _ = prod.try_push(sum * inv);
    }
}

#[inline]
fn push_downmixed_i16(data: &[i16], channels: usize, prod: &mut HeapProd<f32>) {
    if channels == 2 {
        let inv = 0.5 / 32768.0;
        for frame in data.chunks_exact(2) {
            let _ = prod.try_push(((frame[0] as f32) + (frame[1] as f32)) * inv);
        }
        return;
    }
    let inv = 1.0 / ((channels as f32) * 32768.0);
    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0_f32;
        for &s in frame {
            sum += s as f32;
        }
        let _ = prod.try_push(sum * inv);
    }
}

#[inline]
fn push_downmixed_u16(data: &[u16], channels: usize, prod: &mut HeapProd<f32>) {
    let inv = 1.0 / ((channels as f32) * 32768.0);
    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0_f32;
        for &s in frame {
            sum += (s as f32) - 32768.0;
        }
        let _ = prod.try_push(sum * inv);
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
        push_downmixed_f32(&stereo, 2, &mut prod);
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
}
