use anyhow::{anyhow, Context, Result};
use audiopus::coder::{Decoder, Encoder};
use audiopus::{Application, Bandwidth, Bitrate, Channels, SampleRate, Signal};

use crate::config::BitratePreset;

pub const SAMPLE_RATE_HZ: usize = 48_000;
pub const FRAME_SAMPLES: usize = 960; // Exact 20 ms at 48 kHz mono
const OPUS_SET_DTX_REQUEST: i32 = 4016;

pub struct OpusEncoder {
    inner: Encoder,
    current_preset: BitratePreset,
    traffic_masking: bool,
}

impl OpusEncoder {
    #[cfg(test)]
    pub fn new(preset: BitratePreset) -> Result<Self> {
        Self::new_with_mode(preset, false)
    }

    pub fn new_with_mode(preset: BitratePreset, traffic_masking: bool) -> Result<Self> {
        let app = preset_application(preset);
        let mut enc = Encoder::new(SampleRate::Hz48000, Channels::Mono, app)
            .map_err(|e| anyhow!("create Opus encoder: {e:?}"))?;
        configure_encoder(&mut enc, preset, traffic_masking)?;
        Ok(Self {
            inner: enc,
            current_preset: preset,
            traffic_masking,
        })
    }

    pub fn apply_preset(&mut self, preset: BitratePreset) -> Result<()> {
        if self.current_preset == preset {
            return Ok(());
        }
        let app = preset_application(preset);
        if preset_application(self.current_preset) != app {
            // libopus rejects OPUS_SET_APPLICATION once packets have been encoded,
            // so only recreate the persistent encoder when switching Voip <-> Audio mode.
            self.inner = Encoder::new(SampleRate::Hz48000, Channels::Mono, app)
                .map_err(|e| anyhow!("recreate Opus encoder for preset {preset:?}: {e:?}"))?;
        }
        configure_encoder(&mut self.inner, preset, self.traffic_masking)?;
        self.current_preset = preset;
        Ok(())
    }

    /// Switches cleanly between Standard mode (VBR + DTX + FEC) and Traffic Masking mode
    /// (CBR + no DTX + FEC) without resetting the persistent encoder when unnecessary.
    pub fn set_traffic_masking(&mut self, enabled: bool) -> Result<()> {
        if self.traffic_masking == enabled {
            return Ok(());
        }
        self.traffic_masking = enabled;
        configure_encoder(&mut self.inner, self.current_preset, enabled)?;
        Ok(())
    }

    pub fn encode_frame(&self, pcm_960: &[f32], out: &mut [u8]) -> Result<usize> {
        if pcm_960.len() != FRAME_SAMPLES {
            anyhow::bail!(
                "expected {} samples for Opus encode, got {}",
                FRAME_SAMPLES,
                pcm_960.len()
            );
        }
        self.inner
            .encode_float(pcm_960, out)
            .context("Opus encode_float")
    }
}

fn preset_application(preset: BitratePreset) -> Application {
    match preset {
        BitratePreset::Balanced | BitratePreset::High => Application::Voip,
        BitratePreset::Studio => Application::Audio,
    }
}

fn configure_encoder(enc: &mut Encoder, preset: BitratePreset, traffic_masking: bool) -> Result<()> {
    let signal = match preset {
        BitratePreset::Balanced | BitratePreset::High => Signal::Voice,
        BitratePreset::Studio => Signal::Auto,
    };
    enc.set_max_bandwidth(Bandwidth::Fullband)
        .map_err(|e| anyhow!("set max bandwidth: {e:?}"))?;
    enc.set_signal(signal)
        .map_err(|e| anyhow!("set signal: {e:?}"))?;
    enc.set_vbr(!traffic_masking)
        .map_err(|e| anyhow!("set VBR: {e:?}"))?;
    enc.set_encoder_ctl_request(OPUS_SET_DTX_REQUEST, i32::from(!traffic_masking))
        .map_err(|e| anyhow!("set DTX: {e:?}"))?;
    enc.set_complexity(10)
        .map_err(|e| anyhow!("set complexity: {e:?}"))?;
    enc.set_inband_fec(true)
        .map_err(|e| anyhow!("enable inband FEC: {e:?}"))?;
    enc.set_packet_loss_perc(10)
        .map_err(|e| anyhow!("set packet loss perc: {e:?}"))?;
    enc.set_bitrate(Bitrate::BitsPerSecond(preset.bps()))
        .map_err(|e| anyhow!("set bitrate: {e:?}"))?;
    Ok(())
}

pub struct OpusDecoder {
    inner: Decoder,
}

impl OpusDecoder {
    pub fn new() -> Result<Self> {
        let dec = Decoder::new(SampleRate::Hz48000, Channels::Mono)
            .map_err(|e| anyhow!("create Opus decoder: {e:?}"))?;
        Ok(Self { inner: dec })
    }

    pub fn decode_frame(
        &mut self,
        payload: Option<&[u8]>,
        out_960: &mut [f32; FRAME_SAMPLES],
        fec: bool,
    ) -> Result<usize> {
        let pkt: Option<&[u8]> = payload;
        self.inner
            .decode_float(pkt, &mut out_960[..], fec)
            .map_err(|e| anyhow!("Opus decode_float (fec={fec}): {e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_encode_decode_and_fec_recovery() {
        let mut enc = OpusEncoder::new(BitratePreset::High).unwrap();
        let mut dec = OpusDecoder::new().unwrap();

        let mut frame_n = [0.0f32; FRAME_SAMPLES];
        let mut frame_n1 = [0.0f32; FRAME_SAMPLES];
        for i in 0..FRAME_SAMPLES {
            let t0 = i as f32 / SAMPLE_RATE_HZ as f32;
            let t1 = (i + FRAME_SAMPLES) as f32 / SAMPLE_RATE_HZ as f32;
            frame_n[i] = 0.25 * (2.0 * std::f32::consts::PI * 300.0 * t0).sin();
            frame_n1[i] = 0.25 * (2.0 * std::f32::consts::PI * 300.0 * t1).sin();
        }

        let mut pkt_n = [0u8; 1024];
        let len_n = enc.encode_frame(&frame_n, &mut pkt_n).unwrap();
        assert!(len_n > 0 && len_n < 1024);

        let mut pkt_n1 = [0u8; 1024];
        let len_n1 = enc.encode_frame(&frame_n1, &mut pkt_n1).unwrap();
        assert!(len_n1 > 0 && len_n1 < 1024);

        // Normal decode of frame N
        let mut out = [0.0f32; FRAME_SAMPLES];
        let decoded = dec
            .decode_frame(Some(&pkt_n[..len_n]), &mut out, false)
            .unwrap();
        assert_eq!(decoded, FRAME_SAMPLES);

        // Simulate packet N dropped while N+1 arrives: decode N via FEC from N+1, then N+1 normally
        let mut out_fec = [0.0f32; FRAME_SAMPLES];
        let dec_fec = dec
            .decode_frame(Some(&pkt_n1[..len_n1]), &mut out_fec, true)
            .unwrap();
        assert_eq!(dec_fec, FRAME_SAMPLES);

        let mut out_n1 = [0.0f32; FRAME_SAMPLES];
        let dec_n1 = dec
            .decode_frame(Some(&pkt_n1[..len_n1]), &mut out_n1, false)
            .unwrap();
        assert_eq!(dec_n1, FRAME_SAMPLES);

        // Switch smoothly to Studio (96 kbps Audio Fullband)
        enc.apply_preset(BitratePreset::Studio).unwrap();
        let len_studio = enc.encode_frame(&frame_n, &mut pkt_n).unwrap();
        assert!(len_studio > 0 && len_studio < 1024);

        // PLC decode (None)
        let mut out_plc = [0.0f32; FRAME_SAMPLES];
        let dec_plc = dec.decode_frame(None, &mut out_plc, false).unwrap();
        assert_eq!(dec_plc, FRAME_SAMPLES);

        // Toggle Traffic Masking mode (CBR + no DTX + FEC)
        enc.set_traffic_masking(true).unwrap();
        assert!(!enc.inner.vbr().unwrap());
        let len_cbr = enc.encode_frame(&frame_n, &mut pkt_n).unwrap();
        assert!(len_cbr > 0 && len_cbr < 1024);

        enc.set_traffic_masking(false).unwrap();
        assert!(enc.inner.vbr().unwrap());
    }
}
