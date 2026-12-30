pub mod chimes;
pub mod pipewire;

use std::sync::mpsc::Receiver;
pub use tiny_dictate_core::wav::{read_wav_16k_mono, rms_level};

/// Which audio source(s) to record from PipeWire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureSource {
    Mic,
    System,
    MicAndSystem,
}

impl CaptureSource {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mic" => Ok(Self::Mic),
            "system" | "desktop" | "monitor" => Ok(Self::System),
            "mic_and_system" | "both" | "mic+system" => Ok(Self::MicAndSystem),
            other => Err(format!(
                "unknown audio source '{other}' (expected: mic, mic_and_system, system)"
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::System => "system",
            Self::MicAndSystem => "mic_and_system",
        }
    }
}

/// Identifies which physical/logical stream a PCM chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioChannel {
    Mic,
    System,
}

/// Tagged 16 kHz mono f32 audio chunk in `[-1.0, 1.0]`, plus optional non-fatal capture warning.
#[derive(Debug)]
pub struct AudioChunk {
    pub channel: AudioChannel,
    pub samples: Vec<f32>,
    pub warning: Option<String>,
}

/// Trait for live audio capture backends.
pub trait AudioBackend: Send {
    fn start(&self, source: CaptureSource) -> Result<AudioStream, String>;
}

/// Active audio capture stream delivering tagged 16 kHz mono f32 chunks.
pub struct AudioStream {
    pub rx: Receiver<AudioChunk>,
    stopper: Option<Box<dyn FnOnce() + Send>>,
}

impl AudioStream {
    pub fn new(rx: Receiver<AudioChunk>, stopper: impl FnOnce() + Send + 'static) -> Self {
        Self {
            rx,
            stopper: Some(Box::new(stopper)),
        }
    }

    pub fn stop(&mut self) {
        if let Some(stop) = self.stopper.take() {
            stop();
        }
    }
}

impl Drop for AudioStream {
    fn drop(&mut self) {
        self.stop();
    }
}
