use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig, SupportedStreamConfig};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rubato::{
    FftFixedIn, Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::audio::codec::{FRAME_SAMPLES, SAMPLE_RATE_HZ};

const RING_CAPACITY_SAMPLES: usize = SAMPLE_RATE_HZ; // 1 second mono buffer

pub struct PlaybackStreamHandle {
    pub _stream: Stream,
    pub sample_rate: u32,
    pub producer: HeapProd<f32>,
    pub error_flag: Arc<AtomicBool>,
}

pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.output_devices() else {
        return Vec::new();
    };
    devs.filter_map(|d| d.name().ok()).collect()
}

pub fn open_playback_stream(preferred_name: Option<&str>) -> Result<PlaybackStreamHandle> {
    let host = cpal::default_host();
    let device = select_output_device(&host, preferred_name)?;
    let default_cfg = device
        .default_output_config()
        .context("query default output config")?;

    // Prefer native 48 kHz F32 when supported to avoid unnecessary resampling.
    let preferred_cfg = find_preferred_48k_output(&device, &default_cfg);
    let candidates: Vec<SupportedStreamConfig> = if let Some(pref) = preferred_cfg {
        vec![pref, default_cfg]
    } else {
        vec![default_cfg]
    };

    let mut last_err = None;
    for supported in candidates {
        match try_open_playback_with_config(&device, supported) {
            Ok(h) => return Ok(h),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("failed to open output audio stream")))
}

fn find_preferred_48k_output(
    device: &Device,
    default_cfg: &SupportedStreamConfig,
) -> Option<SupportedStreamConfig> {
    if default_cfg.sample_rate().0 == SAMPLE_RATE_HZ as u32 {
        return None;
    }
    let target_rate = cpal::SampleRate(SAMPLE_RATE_HZ as u32);
    let Ok(ranges) = device.supported_output_configs() else {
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

fn try_open_playback_with_config(
    device: &Device,
    supported: SupportedStreamConfig,
) -> Result<PlaybackStreamHandle> {
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let channels = config.channels.max(1) as usize;
    let sample_rate = config.sample_rate.0;

    let rb = HeapRb::<f32>::new(RING_CAPACITY_SAMPLES);
    let (mut producer, mut consumer) = rb.split();
    // Pre-prime 40ms of silence so hardware callback never starts on an empty ringbuf.
    let prime_samples = ((sample_rate as usize) / 25).min(RING_CAPACITY_SAMPLES / 4);
    for _ in 0..prime_samples {
        let _ = producer.try_push(0.0);
    }

    let error_flag = Arc::new(AtomicBool::new(false));
    let err_cb_flag = error_flag.clone();

    let err_fn = move |_err| {
        err_cb_flag.store(true, Ordering::Release);
    };

    // Real-time cpal callback: strictly lock-free ringbuf pops only, duplicating mono into all channels.
    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                pop_upmixed_f32(data, channels, &mut consumer);
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_output_stream(
            &config,
            move |data: &mut [i16], _| {
                pop_upmixed_i16(data, channels, &mut consumer);
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_output_stream(
            &config,
            move |data: &mut [u16], _| {
                pop_upmixed_u16(data, channels, &mut consumer);
            },
            err_fn,
            None,
        )?,
        other => {
            return Err(anyhow!("unsupported output sample format: {other:?}"));
        }
    };

    stream.play().context("start playback stream")?;
    Ok(PlaybackStreamHandle {
        _stream: stream,
        sample_rate,
        producer,
        error_flag,
    })
}

fn select_output_device(host: &cpal::Host, preferred_name: Option<&str>) -> Result<Device> {
    if let Some(name) = preferred_name {
        if let Ok(mut devs) = host.output_devices() {
            if let Some(found) = devs.find(|d| d.name().ok().as_deref() == Some(name)) {
                return Ok(found);
            }
        }
    }
    host.default_output_device()
        .context("no default output audio device available")
}

#[inline]
fn pop_upmixed_f32(data: &mut [f32], channels: usize, cons: &mut HeapCons<f32>) {
    if channels == 1 {
        let popped = cons.pop_slice(data);
        if popped < data.len() {
            data[popped..].fill(0.0);
        }
        return;
    }
    for frame in data.chunks_exact_mut(channels) {
        let s = cons.try_pop().unwrap_or(0.0);
        for ch in frame.iter_mut() {
            *ch = s;
        }
    }
}

#[inline]
fn pop_upmixed_i16(data: &mut [i16], channels: usize, cons: &mut HeapCons<f32>) {
    for frame in data.chunks_exact_mut(channels) {
        let s = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
        let q = (s * 32767.0) as i16;
        for ch in frame.iter_mut() {
            *ch = q;
        }
    }
}

#[inline]
fn pop_upmixed_u16(data: &mut [u16], channels: usize, cons: &mut HeapCons<f32>) {
    for frame in data.chunks_exact_mut(channels) {
        let s = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
        let q = ((s * 32767.0) + 32768.0).clamp(0.0, 65535.0) as u16;
        for ch in frame.iter_mut() {
            *ch = q;
        }
    }
}

enum PlaybackBackendResampler {
    Fft(FftFixedIn<f32>),
    Sinc(SincFixedIn<f32>),
}

impl PlaybackBackendResampler {
    fn output_frames_max(&self) -> usize {
        match self {
            Self::Fft(r) => r.output_frames_max(),
            Self::Sinc(r) => r.output_frames_max(),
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

/// Persistent anti-aliased FFT / Sinc resampler converting 48 kHz mono 960-sample frames
/// cleanly to the OS playback device sample rate outside the real-time cpal callback.
pub struct PlaybackResampler {
    dst_rate: u32,
    resampler: Option<PlaybackBackendResampler>,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
}

impl PlaybackResampler {
    pub fn new(dst_rate: u32) -> Result<Self> {
        let (resampler, out_cap) = if dst_rate == SAMPLE_RATE_HZ as u32 {
            (None, FRAME_SAMPLES)
        } else if (dst_rate as usize) % 100 == 0 {
            let fft = FftFixedIn::<f32>::new(SAMPLE_RATE_HZ, dst_rate as usize, FRAME_SAMPLES, 2, 1)
                .context("construct playback FftFixedIn resampler")?;
            let max_out = fft.output_frames_max();
            (Some(PlaybackBackendResampler::Fft(fft)), max_out)
        } else {
            let ratio = dst_rate as f64 / SAMPLE_RATE_HZ as f64;
            let params = SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: 0.95,
                oversampling_factor: 128,
                interpolation: SincInterpolationType::Cubic,
                window: WindowFunction::BlackmanHarris2,
            };
            let sinc = SincFixedIn::<f32>::new(ratio, 1.05, params, FRAME_SAMPLES, 1)
                .context("construct playback SincFixedIn resampler")?;
            let max_out = sinc.output_frames_max();
            (Some(PlaybackBackendResampler::Sinc(sinc)), max_out)
        };
        Ok(Self {
            dst_rate,
            resampler,
            in_buf: vec![vec![0.0; FRAME_SAMPLES]],
            out_buf: vec![vec![0.0; out_cap.max(FRAME_SAMPLES) + 64]],
        })
    }

    pub fn nominal_frame_samples(&self) -> usize {
        ((FRAME_SAMPLES as u64 * self.dst_rate as u64) / SAMPLE_RATE_HZ as u64).max(1) as usize
    }

    pub fn push_frame(&mut self, frame_960: &[f32; FRAME_SAMPLES], prod: &mut HeapProd<f32>) {
        match &mut self.resampler {
            None => {
                let _ = prod.push_slice(frame_960);
            }
            Some(rs) => {
                self.in_buf[0].copy_from_slice(frame_960);
                let needed_out = rs.output_frames_max();
                if self.out_buf[0].len() < needed_out {
                    self.out_buf[0].resize(needed_out, 0.0);
                }
                if let Ok((_, out_len)) = rs.process_into_buffer(&self.in_buf, &mut self.out_buf) {
                    if out_len > 0 {
                        let _ = prod.push_slice(&self.out_buf[0][..out_len]);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_upmix_duplicates_mono_and_fft_48000_to_44100() {
        let rb = HeapRb::<f32>::new(4096);
        let (mut prod, mut cons) = rb.split();
        prod.push_slice(&[0.25_f32, -0.5_f32]);
        let mut stereo_out = [0.0_f32; 4];
        pop_upmixed_f32(&mut stereo_out, 2, &mut cons);
        assert_eq!(stereo_out, [0.25, 0.25, -0.5, -0.5]);

        let rb2 = HeapRb::<f32>::new(16384);
        let (mut p2, mut c2) = rb2.split();
        let mut rs = PlaybackResampler::new(44_100).unwrap();
        let frame = [0.1_f32; FRAME_SAMPLES];
        for _ in 0..5 {
            rs.push_frame(&frame, &mut p2);
        }
        let mut out = vec![0.0_f32; 8192];
        let popped = c2.pop_slice(&mut out);
        assert!(popped >= 4000);
        assert!(out[..popped].iter().all(|x| x.is_finite()));
    }
}
