use std::any::Any;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anyhow::Result;
use ringbuf::{HeapCons, HeapProd};

/// Active OS or mock capture stream handle.
/// Dropping `_keep_alive` MUST close the underlying microphone stream immediately
/// (preserving on-demand mic privacy on Login screen and after leaving a room).
pub struct CaptureStreamHandle {
    pub sample_rate: u32,
    pub consumer: HeapCons<f32>,
    pub error_flag: Arc<AtomicBool>,
    pub _keep_alive: Box<dyn Any>,
}

/// Active OS or mock playback stream handle.
pub struct PlaybackStreamHandle {
    pub sample_rate: u32,
    pub producer: HeapProd<f32>,
    pub error_flag: Arc<AtomicBool>,
    pub _keep_alive: Box<dyn Any>,
}

/// Platform-agnostic audio device adapter implemented by `ekip-desktop` (`cpal`)
/// and future mobile clients (Android Oboe/AAudio), or [`NullAudioBackend`] for headless tests.
pub trait AudioDeviceBackend: Send + Sync {
    fn list_input_devices(&self) -> Vec<String>;
    fn list_output_devices(&self) -> Vec<String>;
    fn open_capture(&self, preferred_name: Option<&str>) -> Result<CaptureStreamHandle>;
    fn open_playback(&self, preferred_name: Option<&str>) -> Result<PlaybackStreamHandle>;
}

/// Silent in-memory [`AudioDeviceBackend`] for headless integration tests and CI (zero OS audio drivers).
#[derive(Default, Clone)]
pub struct NullAudioBackend {
    pub input_capture_open: Arc<AtomicBool>,
}

impl NullAudioBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

struct CaptureOpenGuard(Arc<AtomicBool>);
impl Drop for CaptureOpenGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

impl AudioDeviceBackend for NullAudioBackend {
    fn list_input_devices(&self) -> Vec<String> {
        vec!["Null Input".to_string()]
    }

    fn list_output_devices(&self) -> Vec<String> {
        vec!["Null Output".to_string()]
    }

    fn open_capture(&self, _preferred_name: Option<&str>) -> Result<CaptureStreamHandle> {
        self.input_capture_open
            .store(true, std::sync::atomic::Ordering::Release);
        let rb = ringbuf::HeapRb::<f32>::new(crate::audio::codec::SAMPLE_RATE_HZ);
        let (_prod, cons) = ringbuf::traits::Split::split(rb);
        Ok(CaptureStreamHandle {
            sample_rate: crate::audio::codec::SAMPLE_RATE_HZ as u32,
            consumer: cons,
            error_flag: Arc::new(AtomicBool::new(false)),
            _keep_alive: Box::new(CaptureOpenGuard(self.input_capture_open.clone())),
        })
    }

    fn open_playback(&self, _preferred_name: Option<&str>) -> Result<PlaybackStreamHandle> {
        let rb = ringbuf::HeapRb::<f32>::new(crate::audio::codec::SAMPLE_RATE_HZ * 2);
        let (prod, _cons) = ringbuf::traits::Split::split(rb);
        Ok(PlaybackStreamHandle {
            sample_rate: crate::audio::codec::SAMPLE_RATE_HZ as u32,
            producer: prod,
            error_flag: Arc::new(AtomicBool::new(false)),
            _keep_alive: Box::new(()),
        })
    }
}
