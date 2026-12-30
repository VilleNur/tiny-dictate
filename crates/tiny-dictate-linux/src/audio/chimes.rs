//! Ultra-lightweight synthesized PipeWire audio feedback chimes (start / stop / cancel).
//! Zero external sound asset files; spawns a fire-and-forget thread so dictation latency is 0 ms.

use std::f32::consts::PI;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;

const CHIME_RATE: u32 = 16_000;

#[derive(Debug, Clone, Copy)]
pub enum ChimeKind {
    Start,
    Stop,
    Cancel,
}

/// Plays a subtle feedback chime asynchronously via `pw-play --raw` if enabled.
pub fn play_async(enabled: bool, volume: f32, kind: ChimeKind) {
    if !enabled || volume <= 0.005 {
        return;
    }
    let vol = volume.clamp(0.0, 1.0);
    thread::Builder::new()
        .name("audio-chime".into())
        .spawn(move || {
            let samples = synthesize(kind);
            let _ = stream_to_pw_play(&samples, vol);
        })
        .ok();
}

fn synthesize(kind: ChimeKind) -> Vec<f32> {
    match kind {
        // Gentle ascending two-tone chime (~95 ms)
        ChimeKind::Start => {
            let mut out = tone(523.25, 0.045, 0.45); // C5
            out.extend_from_slice(&tone(698.46, 0.055, 0.45)); // F5
            out
        }
        // Soft settling descending chime (~95 ms)
        ChimeKind::Stop => {
            let mut out = tone(659.25, 0.042, 0.42); // E5
            out.extend_from_slice(&tone(493.88, 0.055, 0.40)); // B4
            out
        }
        // Brief muted low tick (~65 ms)
        ChimeKind::Cancel => tone(330.0, 0.065, 0.35),
    }
}

fn tone(freq_hz: f32, secs: f32, amp: f32) -> Vec<f32> {
    let n = (CHIME_RATE as f32 * secs) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / CHIME_RATE as f32;
        let norm = i as f32 / n.max(1) as f32;
        // Smooth raised-cosine fade-in / exponential fade-out to avoid clicks.
        let env = if norm < 0.15 {
            0.5 * (1.0 - (PI * norm / 0.15).cos())
        } else {
            ((1.0 - norm) / 0.85).powf(1.6)
        };
        let s = (2.0 * PI * freq_hz * t).sin();
        out.push(s * env * amp);
    }
    out
}

fn stream_to_pw_play(samples: &[f32], volume: f32) -> Result<(), String> {
    let mut child = Command::new("pw-play")
        .args([
            "--raw",
            "--rate",
            &CHIME_RATE.to_string(),
            "--channels",
            "1",
            "--format",
            "f32",
            "--media-role",
            "Notification",
            "--volume",
            &format!("{volume:.2}"),
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pw-play spawn failed: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for &s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let _ = stdin.write_all(&bytes);
    }
    let _ = child.wait();
    Ok(())
}
