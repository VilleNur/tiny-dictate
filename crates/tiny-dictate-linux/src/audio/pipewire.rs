use crate::audio::{AudioBackend, AudioChannel, AudioChunk, AudioStream, CaptureSource};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use tiny_dictate_core::config::AudioConfig;

/// Native PipeWire audio capture supporting:
/// - `Mic` via `pw-record` (respects KDE Plasma's default microphone)
/// - `System` via `parecord --device=@DEFAULT_MONITOR@` (captures KDE's current output monitor)
/// - `MicAndSystem` running both streams concurrently on separate tagged channels with auto-restart
#[derive(Clone)]
pub struct PipeWireBackend {
    target: Option<String>,
    system_target: Option<String>,
    latency: String,
}

impl PipeWireBackend {
    pub fn new(cfg: &AudioConfig) -> Self {
        Self {
            target: cfg.target.clone(),
            system_target: cfg.system_target.clone(),
            latency: cfg.latency.clone(),
        }
    }

    fn spawn_channel(&self, channel: AudioChannel) -> Result<Child, String> {
        match channel {
            AudioChannel::Mic => self.spawn_mic(),
            AudioChannel::System => self.spawn_system_monitor(),
        }
    }

    fn spawn_mic(&self) -> Result<Child, String> {
        let mut cmd = Command::new("pw-record");
        cmd.arg("--raw")
            .arg("--rate")
            .arg(tinyasr::SAMPLE_RATE.to_string())
            .arg("--channels")
            .arg("1")
            .arg("--format")
            .arg("f32")
            .arg("--latency")
            .arg(&self.latency)
            .arg("--media-role")
            .arg("Communication");

        if let Some(target) = &self.target
            && !target.trim().is_empty()
        {
            cmd.arg("--target").arg(target);
        }

        cmd.arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to start pw-record (is PipeWire running?): {e}"))
    }

    fn spawn_system_monitor(&self) -> Result<Child, String> {
        let device = self
            .system_target
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("@DEFAULT_MONITOR@");

        Command::new("parecord")
            .arg("--raw")
            .arg(format!("--device={device}"))
            .arg(format!("--rate={}", tinyasr::SAMPLE_RATE))
            .arg("--channels=1")
            .arg("--format=float32le")
            .arg("--latency-msec=40")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to start parecord monitor ({device}): {e}"))
    }
}

impl AudioBackend for PipeWireBackend {
    fn start(&self, source: CaptureSource) -> Result<AudioStream, String> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<AudioChunk>();
        let mut children: Vec<Arc<Mutex<Option<Child>>>> = Vec::new();

        let wants_mic = matches!(source, CaptureSource::Mic | CaptureSource::MicAndSystem);
        let wants_sys = matches!(source, CaptureSource::System | CaptureSource::MicAndSystem);
        let multi_channel = source == CaptureSource::MicAndSystem;

        if wants_mic {
            let mut child = self.spawn_mic()?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| "pw-record stdout was not captured".to_string())?;
            let child_arc = Arc::new(Mutex::new(Some(child)));
            children.push(Arc::clone(&child_arc));
            spawn_reader_thread(
                "audio-mic",
                AudioChannel::Mic,
                self.clone(),
                multi_channel,
                stdout,
                tx.clone(),
                Arc::clone(&stop_flag),
                child_arc,
            )?;
        }

        if wants_sys {
            match self.spawn_system_monitor() {
                Ok(mut child) => {
                    let stdout = child
                        .stdout
                        .take()
                        .ok_or_else(|| "parecord stdout was not captured".to_string())?;
                    let child_arc = Arc::new(Mutex::new(Some(child)));
                    children.push(Arc::clone(&child_arc));
                    spawn_reader_thread(
                        "audio-system",
                        AudioChannel::System,
                        self.clone(),
                        multi_channel,
                        stdout,
                        tx.clone(),
                        Arc::clone(&stop_flag),
                        child_arc,
                    )?;
                }
                Err(e) => {
                    // Clean up mic child if already started.
                    stop_flag.store(true, Ordering::Relaxed);
                    for c_arc in children {
                        if let Ok(mut guard) = c_arc.lock()
                            && let Some(mut c) = guard.take()
                        {
                            let _ = c.kill();
                            let _ = c.wait();
                        }
                    }
                    return Err(e);
                }
            }
        }

        // Drop original sender so channel closes when all reader threads finish.
        drop(tx);

        let stopper = move || {
            stop_flag.store(true, Ordering::Relaxed);
            for c_arc in children {
                if let Ok(mut guard) = c_arc.lock()
                    && let Some(mut c) = guard.take()
                {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
        };

        Ok(AudioStream::new(rx, stopper))
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_reader_thread(
    name: &str,
    channel: AudioChannel,
    backend: PipeWireBackend,
    multi_channel: bool,
    mut stdout: std::process::ChildStdout,
    tx: mpsc::Sender<AudioChunk>,
    stop_flag: Arc<AtomicBool>,
    child_arc: Arc<Mutex<Option<Child>>>,
) -> Result<(), String> {
    let channel_label = match channel {
        AudioChannel::Mic => "microphone",
        AudioChannel::System => "system audio monitor",
    };

    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            const CHUNK_SAMPLES: usize = 640; // 40 ms @ 16 kHz
            const CHUNK_BYTES: usize = CHUNK_SAMPLES * 4;
            const MAX_RESTARTS: usize = 3;
            let mut buf = vec![0u8; CHUNK_BYTES];
            let mut carry = Vec::<u8>::with_capacity(4);
            let mut restarts = 0usize;

            loop {
                let mut stream_died = false;
                while !stop_flag.load(Ordering::Relaxed) {
                    match stdout.read(&mut buf) {
                        Ok(0) => {
                            stream_died = true;
                            break;
                        }
                        Ok(n) => {
                            let slice = &buf[..n];
                            let mut combined = Vec::with_capacity(carry.len() + slice.len());
                            combined.extend_from_slice(&carry);
                            combined.extend_from_slice(slice);
                            carry.clear();

                            let aligned = combined.len() - (combined.len() % 4);
                            if aligned < combined.len() {
                                carry.extend_from_slice(&combined[aligned..]);
                            }
                            if aligned == 0 {
                                continue;
                            }

                            let mut samples = Vec::with_capacity(aligned / 4);
                            for b in combined[..aligned].as_chunks::<4>().0 {
                                let v = f32::from_le_bytes(*b);
                                samples.push(if v.is_finite() { v } else { 0.0 });
                            }
                            if tx
                                .send(AudioChunk {
                                    channel,
                                    samples,
                                    warning: None,
                                })
                                .is_err()
                            {
                                stream_died = false;
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            stream_died = true;
                            break;
                        }
                    }
                }

                if let Ok(mut guard) = child_arc.lock()
                    && let Some(mut c) = guard.take()
                {
                    let _ = c.kill();
                    let _ = c.wait();
                }

                if !stream_died || stop_flag.load(Ordering::Relaxed) {
                    break;
                }

                if restarts < MAX_RESTARTS {
                    restarts += 1;
                    let _ = tx.send(AudioChunk {
                        channel,
                        samples: Vec::new(),
                        warning: Some(format!(
                            "{channel_label} capture interrupted — restarting ({restarts}/{MAX_RESTARTS})..."
                        )),
                    });
                    thread::sleep(Duration::from_millis(300));
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    match backend.spawn_channel(channel) {
                        Ok(mut new_child) => {
                            if let Some(new_stdout) = new_child.stdout.take() {
                                if let Ok(mut guard) = child_arc.lock() {
                                    *guard = Some(new_child);
                                }
                                stdout = new_stdout;
                                carry.clear();
                                continue;
                            } else {
                                let _ = new_child.kill();
                                let _ = new_child.wait();
                            }
                        }
                        Err(err) => {
                            let _ = tx.send(AudioChunk {
                                channel,
                                samples: Vec::new(),
                                warning: Some(format!(
                                    "failed to restart {channel_label}: {err}"
                                )),
                            });
                        }
                    }
                }

                let final_msg = if multi_channel {
                    format!(
                        "{channel_label} capture stopped; continuing recording with the remaining audio channel."
                    )
                } else {
                    format!("{channel_label} capture stopped unexpectedly.")
                };
                let _ = tx.send(AudioChunk {
                    channel,
                    samples: Vec::new(),
                    warning: Some(final_msg),
                });
                break;
            }
        })
        .map_err(|e| format!("failed to spawn {name} reader thread: {e}"))?;
    Ok(())
}
