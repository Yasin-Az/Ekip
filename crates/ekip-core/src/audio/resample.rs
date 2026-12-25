use anyhow::{anyhow, Context, Result};
use ringbuf::traits::{Consumer, Producer};
use ringbuf::{HeapCons, HeapProd};
use rubato::{
    FftFixedIn, FftFixedOut, Resampler, SincFixedIn, SincFixedOut, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};

use crate::audio::codec::{FRAME_SAMPLES, SAMPLE_RATE_HZ};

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
/// cleanly into 48 kHz mono 960-sample frames outside the real-time audio callback.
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

/// Persistent anti-aliased FFT / Sinc resampler converting 48 kHz stereo 960-sample frames
/// cleanly to the OS playback device sample rate as interleaved stereo samples outside the audio callback.
pub struct PlaybackResampler {
    dst_rate: u32,
    resampler: Option<PlaybackBackendResampler>,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
    interleaved_scratch: Vec<f32>,
}

impl PlaybackResampler {
    pub fn new(dst_rate: u32) -> Result<Self> {
        let (resampler, out_cap) = if dst_rate == SAMPLE_RATE_HZ as u32 {
            (None, FRAME_SAMPLES)
        } else if (dst_rate as usize) % 100 == 0 {
            let fft = FftFixedIn::<f32>::new(SAMPLE_RATE_HZ, dst_rate as usize, FRAME_SAMPLES, 2, 2)
                .context("construct playback FftFixedIn stereo resampler")?;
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
            let sinc = SincFixedIn::<f32>::new(ratio, 1.05, params, FRAME_SAMPLES, 2)
                .context("construct playback SincFixedIn stereo resampler")?;
            let max_out = sinc.output_frames_max();
            (Some(PlaybackBackendResampler::Sinc(sinc)), max_out)
        };
        let buf_frames = out_cap.max(FRAME_SAMPLES) + 64;
        Ok(Self {
            dst_rate,
            resampler,
            in_buf: vec![vec![0.0; FRAME_SAMPLES]; 2],
            out_buf: vec![vec![0.0; buf_frames]; 2],
            interleaved_scratch: vec![0.0; buf_frames * 2],
        })
    }

    /// Total interleaved stereo samples (`L + R`) produced per 20 ms tick.
    pub fn nominal_frame_samples(&self) -> usize {
        (((FRAME_SAMPLES as u64 * self.dst_rate as u64) / SAMPLE_RATE_HZ as u64).max(1) as usize)
            * 2
    }

    pub fn push_stereo_frame(
        &mut self,
        left_960: &[f32; FRAME_SAMPLES],
        right_960: &[f32; FRAME_SAMPLES],
        prod: &mut HeapProd<f32>,
    ) {
        match &mut self.resampler {
            None => {
                let total = FRAME_SAMPLES * 2;
                if self.interleaved_scratch.len() < total {
                    self.interleaved_scratch.resize(total, 0.0);
                }
                for i in 0..FRAME_SAMPLES {
                    self.interleaved_scratch[i * 2] = left_960[i];
                    self.interleaved_scratch[i * 2 + 1] = right_960[i];
                }
                let _ = prod.push_slice(&self.interleaved_scratch[..total]);
            }
            Some(rs) => {
                self.in_buf[0].copy_from_slice(left_960);
                self.in_buf[1].copy_from_slice(right_960);
                let needed_out = rs.output_frames_max();
                if self.out_buf[0].len() < needed_out {
                    self.out_buf[0].resize(needed_out, 0.0);
                }
                if self.out_buf[1].len() < needed_out {
                    self.out_buf[1].resize(needed_out, 0.0);
                }
                if let Ok((_, out_len)) = rs.process_into_buffer(&self.in_buf, &mut self.out_buf) {
                    if out_len > 0 {
                        let total = out_len * 2;
                        if self.interleaved_scratch.len() < total {
                            self.interleaved_scratch.resize(total, 0.0);
                        }
                        for i in 0..out_len {
                            self.interleaved_scratch[i * 2] = self.out_buf[0][i];
                            self.interleaved_scratch[i * 2 + 1] = self.out_buf[1][i];
                        }
                        let _ = prod.push_slice(&self.interleaved_scratch[..total]);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::traits::Split;
    use ringbuf::HeapRb;

    #[test]
    fn capture_fft_44100_to_48000_and_playback_48k_to_44100() {
        let rb = HeapRb::<f32>::new(16384);
        let (mut p, mut c) = rb.split();
        let mut cap_rs = CaptureResampler::new(44_100).unwrap();
        let samples_44k: Vec<f32> = (0..4410)
            .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44100.0).sin())
            .collect();
        p.push_slice(&samples_44k);
        let mut out_frames = 0;
        let mut out = [0.0_f32; FRAME_SAMPLES];
        while cap_rs.pull_frame(&mut c, &mut out) {
            assert!(out.iter().all(|x| x.is_finite()));
            out_frames += 1;
        }
        assert!(out_frames >= 4);

        let rb2 = HeapRb::<f32>::new(32768);
        let (mut p2, mut c2) = rb2.split();
        let mut pb_rs = PlaybackResampler::new(44_100).unwrap();
        let left = [0.1_f32; FRAME_SAMPLES];
        let right = [-0.2_f32; FRAME_SAMPLES];
        for _ in 0..5 {
            pb_rs.push_stereo_frame(&left, &right, &mut p2);
        }
        let mut out2 = vec![0.0_f32; 16384];
        let popped = c2.pop_slice(&mut out2);
        assert!(popped >= 8000);
        assert!(out2[..popped].iter().all(|x| x.is_finite()));
    }
}
