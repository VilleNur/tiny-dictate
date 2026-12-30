use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Computes root-mean-square amplitude in `0.0..=1.0` for overlay/widget level meters.
pub fn rms_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&x| x * x).sum();
    (sum_sq / samples.len() as f32).sqrt().clamp(0.0, 1.0)
}

/// Minimal RIFF WAV reader supporting PCM16 and IEEE Float32, mono or multi-channel,
/// automatically downmixed to mono and resampled to 16 kHz for `tinyasr`.
pub fn read_wav_16k_mono(path: &Path) -> Result<Vec<f32>, String> {
    let mut data = Vec::new();
    File::open(path)
        .and_then(|mut f| f.read_to_end(&mut data))
        .map_err(|e| format!("failed to read WAV {}: {e}", path.display()))?;

    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(format!("{} is not a valid RIFF/WAVE file", path.display()));
    }

    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut pcm_bytes: Option<&[u8]> = None;

    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(size).min(data.len());
        let body = &data[body_start..body_end];

        if id == b"fmt " && body.len() >= 16 {
            audio_format = u16::from_le_bytes(body[0..2].try_into().unwrap());
            channels = u16::from_le_bytes(body[2..4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            bits_per_sample = u16::from_le_bytes(body[14..16].try_into().unwrap());
        } else if id == b"data" {
            pcm_bytes = Some(body);
        }

        pos = body_start + size + (size & 1);
    }

    let raw = pcm_bytes.ok_or_else(|| "WAV file missing 'data' chunk".to_string())?;
    if channels == 0 || sample_rate == 0 {
        return Err("WAV file missing valid 'fmt ' chunk".to_string());
    }

    let ch = channels as usize;
    let mono: Vec<f32> = match (audio_format, bits_per_sample) {
        (1, 16) => {
            let frame_bytes = 2 * ch;
            raw.chunks_exact(frame_bytes)
                .map(|frame| {
                    let sum: f32 = frame
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|s| i16::from_le_bytes(*s) as f32 / 32768.0)
                        .sum();
                    sum / ch as f32
                })
                .collect()
        }
        (3, 32) => {
            let frame_bytes = 4 * ch;
            raw.chunks_exact(frame_bytes)
                .map(|frame| {
                    let sum: f32 = frame
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|s| f32::from_le_bytes(*s))
                        .sum();
                    sum / ch as f32
                })
                .collect()
        }
        _ => {
            return Err(format!(
                "unsupported WAV format (format={audio_format}, bits={bits_per_sample}); convert with `ffmpeg -i in -ar 16000 -ac 1 out.wav`"
            ));
        }
    };

    if sample_rate == tinyasr::SAMPLE_RATE {
        Ok(mono)
    } else {
        Ok(tinyasr::lid::resample(&mono, sample_rate, tinyasr::SAMPLE_RATE))
    }
}
