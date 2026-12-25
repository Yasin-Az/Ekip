use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, StreamConfig, SupportedStreamConfig};
use ekip_core::audio::codec::SAMPLE_RATE_HZ;
use ekip_core::audio::device::{AudioDeviceBackend, CaptureStreamHandle, PlaybackStreamHandle};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

const CAPTURE_RING_SAMPLES: usize = SAMPLE_RATE_HZ; // 1 s mono
const PLAYBACK_RING_SAMPLES: usize = SAMPLE_RATE_HZ * 2; // 1 s interleaved stereo (L, R)

/// Windows/desktop `cpal` implementation of [`ekip_core::audio::AudioDeviceBackend`].
/// Preserves native 48 kHz preference, hot-plug error detection, on-demand stream lifetime,
/// and lock-free single-active-channel stereo mic downmix compensation.
#[derive(Default, Clone)]
pub struct CpalAudioBackend;

impl CpalAudioBackend {
    pub fn new() -> Self {
        Self
    }
}

impl AudioDeviceBackend for CpalAudioBackend {
    fn list_input_devices(&self) -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devs) = host.input_devices() else {
            return Vec::new();
        };
        devs.filter_map(|d| d.name().ok()).collect()
    }

    fn list_output_devices(&self) -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devs) = host.output_devices() else {
            return Vec::new();
        };
        devs.filter_map(|d| d.name().ok()).collect()
    }

    fn open_capture(&self, preferred_name: Option<&str>) -> Result<CaptureStreamHandle> {
        let host = cpal::default_host();
        let device = select_input_device(&host, preferred_name)?;
        let default_cfg = device
            .default_input_config()
            .context("query default input config")?;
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

    fn open_playback(&self, preferred_name: Option<&str>) -> Result<PlaybackStreamHandle> {
        let host = cpal::default_host();
        let device = select_output_device(&host, preferred_name)?;
        let default_cfg = device
            .default_output_config()
            .context("query default output config")?;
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

fn try_open_capture_with_config(
    device: &Device,
    supported: SupportedStreamConfig,
) -> Result<CaptureStreamHandle> {
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let channels = config.channels.max(1) as usize;
    let sample_rate = config.sample_rate.0;

    let rb = HeapRb::<f32>::new(CAPTURE_RING_SAMPLES);
    let (mut producer, consumer) = rb.split();
    let error_flag = Arc::new(AtomicBool::new(false));
    let err_cb_flag = error_flag.clone();

    let err_fn = move |_err| {
        err_cb_flag.store(true, Ordering::Release);
    };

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
        sample_rate,
        consumer,
        error_flag,
        _keep_alive: Box::new(stream),
    })
}

fn try_open_playback_with_config(
    device: &Device,
    supported: SupportedStreamConfig,
) -> Result<PlaybackStreamHandle> {
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let channels = config.channels.max(1) as usize;
    let sample_rate = config.sample_rate.0;

    let rb = HeapRb::<f32>::new(PLAYBACK_RING_SAMPLES);
    let (mut producer, mut consumer) = rb.split();
    let prime_samples = (((sample_rate as usize) / 25) * 2).min(PLAYBACK_RING_SAMPLES / 4);
    for _ in 0..prime_samples {
        let _ = producer.try_push(0.0);
    }

    let error_flag = Arc::new(AtomicBool::new(false));
    let err_cb_flag = error_flag.clone();
    let err_fn = move |_err| {
        err_cb_flag.store(true, Ordering::Release);
    };

    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                pop_stereo_f32(data, channels, &mut consumer);
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_output_stream(
            &config,
            move |data: &mut [i16], _| {
                pop_stereo_i16(data, channels, &mut consumer);
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_output_stream(
            &config,
            move |data: &mut [u16], _| {
                pop_stereo_u16(data, channels, &mut consumer);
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
        sample_rate,
        producer,
        error_flag,
        _keep_alive: Box::new(stream),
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

const MAX_TRACKED_CHANNELS: usize = 16;
const CH_EMA_ALPHA: f32 = 0.0005;
const CH_SILENT_RATIO: f32 = 0.02;
const CH_ACTIVE_FLOOR: f32 = 1e-4;
const CH_COMP_UP_ALPHA: f32 = 0.001;
const CH_COMP_DOWN_ALPHA: f32 = 0.005;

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

#[inline]
fn pop_stereo_f32(data: &mut [f32], channels: usize, cons: &mut HeapCons<f32>) {
    if channels == 1 {
        for sample in data.iter_mut() {
            let l = cons.try_pop().unwrap_or(0.0);
            let r = cons.try_pop().unwrap_or(0.0);
            *sample = 0.5 * (l + r);
        }
        return;
    }
    for frame in data.chunks_exact_mut(channels) {
        let l = cons.try_pop().unwrap_or(0.0);
        let r = cons.try_pop().unwrap_or(0.0);
        frame[0] = l;
        frame[1] = r;
        for ch in frame[2..].iter_mut() {
            *ch = 0.0;
        }
    }
}

#[inline]
fn pop_stereo_i16(data: &mut [i16], channels: usize, cons: &mut HeapCons<f32>) {
    if channels == 1 {
        for sample in data.iter_mut() {
            let l = cons.try_pop().unwrap_or(0.0);
            let r = cons.try_pop().unwrap_or(0.0);
            let s = (0.5 * (l + r)).clamp(-1.0, 1.0);
            *sample = (s * 32767.0) as i16;
        }
        return;
    }
    for frame in data.chunks_exact_mut(channels) {
        let l = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
        let r = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
        frame[0] = (l * 32767.0) as i16;
        frame[1] = (r * 32767.0) as i16;
        for ch in frame[2..].iter_mut() {
            *ch = 0;
        }
    }
}

#[inline]
fn pop_stereo_u16(data: &mut [u16], channels: usize, cons: &mut HeapCons<f32>) {
    if channels == 1 {
        for sample in data.iter_mut() {
            let l = cons.try_pop().unwrap_or(0.0);
            let r = cons.try_pop().unwrap_or(0.0);
            let s = (0.5 * (l + r)).clamp(-1.0, 1.0);
            *sample = ((s * 32767.0) + 32768.0).clamp(0.0, 65535.0) as u16;
        }
        return;
    }
    for frame in data.chunks_exact_mut(channels) {
        let l = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
        let r = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
        frame[0] = ((l * 32767.0) + 32768.0).clamp(0.0, 65535.0) as u16;
        frame[1] = ((r * 32767.0) + 32768.0).clamp(0.0, 65535.0) as u16;
        for ch in frame[2..].iter_mut() {
            *ch = 32768;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_downmix_and_single_active_channel_recovery() {
        let rb = HeapRb::<f32>::new(8192);
        let (mut prod, mut cons) = rb.split();
        let stereo = [0.6_f32, -0.2_f32, 0.4_f32, 0.4_f32];
        let mut dm = ChannelDownmixer::new(2);
        push_downmixed_f32(&stereo, 2, &mut dm, &mut prod);
        let mut mono = [0.0_f32; 2];
        assert_eq!(cons.pop_slice(&mut mono), 2);
        assert!((mono[0] - 0.2).abs() < 1e-6);
        assert!((mono[1] - 0.4).abs() < 1e-6);

        let frames = 12_000usize;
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
        let rb2 = HeapRb::<f32>::new(frames + 16);
        let (mut p2, mut c2) = rb2.split();
        let mut dm2 = ChannelDownmixer::new(2);
        push_downmixed_f32(&one_sided, 2, &mut dm2, &mut p2);
        let mut out = vec![0.0_f32; frames];
        assert_eq!(c2.pop_slice(&mut out), frames);
        let peak_out = out[frames - 960..]
            .iter()
            .fold(0.0_f32, |acc, &x| acc.max(x.abs()));
        assert!((peak_out - peak_in).abs() < 0.015);
    }

    #[test]
    fn stereo_output_preserves_lr_and_downmixes_mono() {
        let rb = HeapRb::<f32>::new(4096);
        let (mut prod, mut cons) = rb.split();
        prod.push_slice(&[0.25_f32, -0.5_f32, 0.8_f32, 0.2_f32]);
        let mut stereo_out = [0.0_f32; 4];
        pop_stereo_f32(&mut stereo_out, 2, &mut cons);
        assert_eq!(stereo_out, [0.25, -0.5, 0.8, 0.2]);

        prod.push_slice(&[0.8_f32, -0.2_f32]);
        let mut mono_out = [0.0_f32; 1];
        pop_stereo_f32(&mut mono_out, 1, &mut cons);
        assert!((mono_out[0] - 0.3).abs() < 1e-6);
    }
}
