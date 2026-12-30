//! High-level, thread-safe Live Meeting engine built on `tiny-dictate-core`.
//!
//! Designed so mobile frontends (Android via C-ABI/JNI) or desktop clients can drive
//! real-time multilingual transcription, WeSpeaker speaker diarization, named voiceprints,
//! live timestamped bookmarks, crash-proof incremental Markdown archiving, 1-click speaker
//! renaming, and AI prompt export without managing TinyASR lifetimes directly.

use crate::ai;
use crate::archive::{self, LiveMeetingWriter};
use crate::attachments::{self, AttachmentPatch, MeetingAttachment};
use crate::config::Config;
use crate::engine::router::LanguageRouter;
use crate::engine::{ModelStore, Utterance, join_words};
use crate::models::{self, LANG_CATALOG, LID_FILE, VAD_FILE};
use crate::pipeline::{Pipeline, TranscriptContext};
use crate::protocol::{CatalogEntry, DictationState, HistoryEntry, VoiceProfileInfo};
use crate::speaker::{
    self, SPEAKER_MODEL_FILE, SPEAKER_MODEL_URL, SpeakerModel, SpeakerTracker, SpeakerTurn,
    VoiceProfile,
};
use crate::wav;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

/// Download descriptor exposed to platform-native downloaders (e.g. Android `HttpURLConnection`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelFileSpec {
    pub filename: String,
    pub url: String,
    pub gzipped: bool,
    pub downloaded: bool,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Lightweight live recording state polled cheaply while recording (never serializes
/// full history, speaker embeddings, or the 39-language catalog).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveMeetingState {
    pub state: String,
    pub models_ready: bool,
    pub models_loading: bool,
    pub audio_level: f32,
    pub elapsed_secs: f32,
    pub detected_lang: String,
    pub detected_confidence: f32,
    pub committed_text: String,
    pub provisional_text: String,
    pub last_bookmark: String,
    #[serde(default)]
    pub live_attachments_count: usize,
    pub last_error: Option<String>,
}

/// Live UI snapshot polled cheaply (lock-free of inference) by mobile/GUI frontends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingSnapshot {
    pub state: DictationState,
    pub models_ready: bool,
    pub models_loading: bool,
    pub language_mode: String,
    pub active_languages: Vec<String>,
    pub loaded_languages: Vec<String>,
    pub lid_enabled: bool,
    pub detected_lang: String,
    pub detected_confidence: f32,
    pub audio_level: f32,
    pub elapsed_secs: f32,
    pub committed_text: String,
    pub provisional_text: String,
    pub last_bookmark: String,
    pub diarization_enabled: bool,
    pub speaker_threshold: f32,
    pub speaker_model_downloaded: bool,
    pub speaker_model_loaded: bool,
    pub voices: Vec<VoiceProfileInfo>,
    pub context_phrases: Vec<String>,
    pub ai_prompt_template: String,
    pub catalog: Vec<CatalogEntry>,
    pub core_files: Vec<ModelFileSpec>,
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub live_attachments: Vec<MeetingAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_attachments_dir: Option<String>,
    pub last_error: Option<String>,
}

enum EngineCmd {
    ReloadModels {
        reply: mpsc::Sender<Result<(), String>>,
    },
    StartMeeting {
        lang_override: Option<String>,
        reply: mpsc::Sender<Result<(), String>>,
    },
    PushPcm(Vec<f32>),
    AddBookmark {
        note: String,
        reply: mpsc::Sender<Result<String, String>>,
    },
    AttachImage {
        entry_id: Option<u64>,
        source_path: String,
        title: Option<String>,
        comment: Option<String>,
        timestamp_secs: Option<f32>,
        reply: mpsc::Sender<Result<MeetingAttachment, String>>,
    },
    UpdateAttachment {
        entry_id: Option<u64>,
        attachment_id: String,
        patch: AttachmentPatch,
        reply: mpsc::Sender<Result<MeetingAttachment, String>>,
    },
    RemoveAttachment {
        entry_id: Option<u64>,
        attachment_id: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    StopMeeting {
        reply: mpsc::Sender<Result<Option<HistoryEntry>, String>>,
    },
    CancelMeeting {
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetLanguageMode {
        mode: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetActiveLanguages {
        langs: Vec<String>,
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetDiarization {
        enabled: bool,
        threshold: Option<f32>,
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetVocabulary {
        phrases: Vec<String>,
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetAiPrompt {
        template: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    EnrollVoice {
        name: String,
        samples: Vec<f32>,
        temporary: bool,
        reply: mpsc::Sender<Result<Vec<VoiceProfileInfo>, String>>,
    },
    ClearTempVoices {
        reply: mpsc::Sender<Result<(), String>>,
    },
    ImportVoicesJson {
        raw_json: String,
        reply: mpsc::Sender<Result<Vec<VoiceProfileInfo>, String>>,
    },
    DeleteVoice {
        name: String,
        reply: mpsc::Sender<Result<Vec<VoiceProfileInfo>, String>>,
    },
    RenameSpeaker {
        id: u64,
        from: String,
        to: String,
        learn_voice: bool,
        reply: mpsc::Sender<Result<HistoryEntry, String>>,
    },
    BuildAiPrompt {
        id: u64,
        reply: mpsc::Sender<Result<String, String>>,
    },
    DeleteMeeting {
        id: u64,
        delete_file: bool,
        reply: mpsc::Sender<Result<(), String>>,
    },
    Shutdown,
}

/// Thread-safe Live Meeting engine backed by a single 0%-idle-CPU worker thread.
pub struct MeetingEngine {
    tx: mpsc::Sender<EngineCmd>,
    snapshot: Arc<Mutex<MeetingSnapshot>>,
    worker: Option<JoinHandle<()>>,
}

impl MeetingEngine {
    /// Creates a new `MeetingEngine` storing config, history, voices, and Markdown archives
    /// inside `data_dir` and reading/writing model packs inside `models_dir`.
    pub fn new(data_dir: PathBuf, models_dir: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&data_dir)
            .map_err(|e| format!("failed to create data_dir {}: {e}", data_dir.display()))?;
        fs::create_dir_all(&models_dir)
            .map_err(|e| format!("failed to create models_dir {}: {e}", models_dir.display()))?;

        let config_path = data_dir.join("config.toml");
        let mut startup_errors: Vec<String> = Vec::new();
        let mut cfg = match Config::load(Some(&config_path)) {
            Ok(c) => c,
            Err(e) => {
                let ts = now_ms() / 1000;
                let backup = config_path.with_extension(format!("toml.corrupt-{ts}"));
                let _ = fs::rename(&config_path, &backup);
                startup_errors.push(format!(
                    "config.toml was corrupt ({e}) and moved to {}",
                    backup.display()
                ));
                Config::default()
            }
        };
        cfg.general.models_dir = Some(models_dir.clone());
        cfg.archive.dir = Some(data_dir.join("archive"));
        cfg.archive.enabled = true;
        cfg.archive.persist_history = true;
        cfg.diarization.meeting_mode = true;
        if cfg.engine.threads == 0 {
            cfg.engine.threads = 4;
        }

        let history_path = data_dir.join("history.jsonl");
        let voices_path = data_dir.join("voices.json");

        let (mut history, mut next_id) = archive::load_history(&history_path, 50);
        if archive::recover_orphan_meetings(&cfg.archive_dir(), &mut history, &mut next_id, 50) > 0
        {
            let _ = archive::save_history(&history_path, &history);
        }
        let voice_load = speaker::load_voices_checked(&voices_path);
        let voices = voice_load.voices;
        let voices_save_blocked = voice_load.save_blocked;
        if let Some(ve) = voice_load.error {
            startup_errors.push(ve);
        }
        let init_err = if startup_errors.is_empty() {
            None
        } else {
            Some(startup_errors.join("; "))
        };

        let models_on_disk = models_dir.join(VAD_FILE).exists()
            && cfg.languages.active.iter().all(|code| {
                models::pack_for_lang(code, &cfg.languages.pack_overrides)
                    .map(|p| models_dir.join(p).exists())
                    .unwrap_or(false)
            });

        let mut initial_snap = build_snapshot(
            DictationState::Idle,
            &cfg,
            None,
            None,
            &voices,
            &history,
            "",
            0.0,
            0.0,
            0.0,
            "",
            "",
            "",
            init_err.clone(),
        );
        initial_snap.models_loading = models_on_disk;
        let snapshot = Arc::new(Mutex::new(initial_snap));
        let snap_clone = Arc::clone(&snapshot);
        let (tx, rx) = mpsc::channel();

        let worker = thread::Builder::new()
            .name("tiny-dictate-meeting".to_string())
            .spawn(move || {
                worker_loop(
                    cfg,
                    config_path,
                    history_path,
                    voices_path,
                    history,
                    next_id,
                    voices,
                    voices_save_blocked,
                    init_err,
                    snap_clone,
                    rx,
                );
            })
            .map_err(|e| format!("failed to spawn meeting worker thread: {e}"))?;

        Ok(Self {
            tx,
            snapshot,
            worker: Some(worker),
        })
    }

    /// Cheap, non-blocking snapshot of current live state, transcript, settings, and history.
    pub fn snapshot(&self) -> MeetingSnapshot {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Tiny live-only state for high-frequency Android UI polling while recording (avoids
    /// serializing full history, speaker embeddings, and the 39-language catalog every 120 ms).
    pub fn live_state(&self) -> LiveMeetingState {
        let g = self
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let state = match g.state {
            DictationState::Idle => "idle",
            DictationState::Listening => "listening",
            DictationState::Finalizing => "finalizing",
        };
        LiveMeetingState {
            state: state.to_string(),
            models_ready: g.models_ready,
            models_loading: g.models_loading,
            audio_level: g.audio_level,
            elapsed_secs: g.elapsed_secs,
            detected_lang: g.detected_lang.clone(),
            detected_confidence: g.detected_confidence,
            committed_text: g.committed_text.clone(),
            provisional_text: g.provisional_text.clone(),
            last_bookmark: g.last_bookmark.clone(),
            live_attachments_count: g.live_attachments.len(),
            last_error: g.last_error.clone(),
        }
    }

    /// Loads (or reloads) models from `models_dir` into RAM. Call after downloading models.
    pub fn reload_models(&self) -> Result<(), String> {
        self.call(|reply| EngineCmd::ReloadModels { reply })
    }

    pub fn start_meeting(&self, lang_override: Option<String>) -> Result<(), String> {
        self.call(|reply| EngineCmd::StartMeeting {
            lang_override,
            reply,
        })
    }

    /// Non-blocking PCM push (`16 kHz mono f32` in `[-1.0, 1.0]`). Safe to call from an audio thread.
    pub fn push_pcm(&self, samples: Vec<f32>) {
        if !samples.is_empty() {
            let _ = self.tx.send(EngineCmd::PushPcm(samples));
        }
    }

    pub fn add_bookmark(&self, note: String) -> Result<String, String> {
        self.call(|reply| EngineCmd::AddBookmark { note, reply })
    }

    pub fn attach_image(
        &self,
        entry_id: Option<u64>,
        source_path: String,
        title: Option<String>,
        comment: Option<String>,
        timestamp_secs: Option<f32>,
    ) -> Result<MeetingAttachment, String> {
        self.call(|reply| EngineCmd::AttachImage {
            entry_id,
            source_path,
            title,
            comment,
            timestamp_secs,
            reply,
        })
    }

    pub fn update_attachment(
        &self,
        entry_id: Option<u64>,
        attachment_id: String,
        patch: AttachmentPatch,
    ) -> Result<MeetingAttachment, String> {
        self.call(|reply| EngineCmd::UpdateAttachment {
            entry_id,
            attachment_id,
            patch,
            reply,
        })
    }

    pub fn remove_attachment(
        &self,
        entry_id: Option<u64>,
        attachment_id: String,
    ) -> Result<(), String> {
        self.call(|reply| EngineCmd::RemoveAttachment {
            entry_id,
            attachment_id,
            reply,
        })
    }

    pub fn stop_meeting(&self) -> Result<Option<HistoryEntry>, String> {
        self.call(|reply| EngineCmd::StopMeeting { reply })
    }

    pub fn cancel_meeting(&self) -> Result<(), String> {
        self.call(|reply| EngineCmd::CancelMeeting { reply })
    }

    pub fn set_language_mode(&self, mode: String) -> Result<(), String> {
        self.call(|reply| EngineCmd::SetLanguageMode { mode, reply })
    }

    pub fn set_active_languages(&self, langs: Vec<String>) -> Result<(), String> {
        self.call(|reply| EngineCmd::SetActiveLanguages { langs, reply })
    }

    pub fn set_diarization(&self, enabled: bool, threshold: Option<f32>) -> Result<(), String> {
        self.call(|reply| EngineCmd::SetDiarization {
            enabled,
            threshold,
            reply,
        })
    }

    pub fn set_vocabulary(&self, phrases: Vec<String>) -> Result<(), String> {
        self.call(|reply| EngineCmd::SetVocabulary { phrases, reply })
    }

    pub fn set_ai_prompt(&self, template: String) -> Result<(), String> {
        self.call(|reply| EngineCmd::SetAiPrompt { template, reply })
    }

    pub fn enroll_voice(
        &self,
        name: String,
        samples: Vec<f32>,
    ) -> Result<Vec<VoiceProfileInfo>, String> {
        self.enroll_voice_with_scope(name, samples, false)
    }

    /// Enrolls a voiceprint either permanently (`temporary = false`, saved in `voices.json`) or
    /// temporarily for the next meeting (`temporary = true`, used by Pre-Meeting Roll Call for guests).
    pub fn enroll_voice_with_scope(
        &self,
        name: String,
        samples: Vec<f32>,
        temporary: bool,
    ) -> Result<Vec<VoiceProfileInfo>, String> {
        self.call(|reply| EngineCmd::EnrollVoice {
            name,
            samples,
            temporary,
            reply,
        })
    }

    pub fn clear_temp_voices(&self) -> Result<(), String> {
        self.call(|reply| EngineCmd::ClearTempVoices { reply })
    }

    pub fn import_voices_json(&self, raw_json: String) -> Result<Vec<VoiceProfileInfo>, String> {
        self.call(|reply| EngineCmd::ImportVoicesJson { raw_json, reply })
    }

    pub fn delete_voice(&self, name: String) -> Result<Vec<VoiceProfileInfo>, String> {
        self.call(|reply| EngineCmd::DeleteVoice { name, reply })
    }

    pub fn rename_speaker(
        &self,
        id: u64,
        from: String,
        to: String,
        learn_voice: bool,
    ) -> Result<HistoryEntry, String> {
        self.call(|reply| EngineCmd::RenameSpeaker {
            id,
            from,
            to,
            learn_voice,
            reply,
        })
    }

    pub fn build_ai_prompt(&self, id: u64) -> Result<String, String> {
        self.call(|reply| EngineCmd::BuildAiPrompt { id, reply })
    }

    pub fn delete_meeting(&self, id: u64, delete_file: bool) -> Result<(), String> {
        self.call(|reply| EngineCmd::DeleteMeeting {
            id,
            delete_file,
            reply,
        })
    }

    fn call<T>(&self, make: impl FnOnce(mpsc::Sender<Result<T, String>>) -> EngineCmd) -> Result<T, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(make(reply_tx))
            .map_err(|_| "meeting engine worker stopped".to_string())?;
        reply_rx
            .recv()
            .map_err(|_| "meeting engine worker closed reply channel".to_string())?
    }
}

impl Drop for MeetingEngine {
    fn drop(&mut self) {
        let _ = self.tx.send(EngineCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn make_router(cfg: &Config, store: Option<&ModelStore>) -> LanguageRouter {
    let loaded = store
        .map(|s| s.loaded_languages().to_vec())
        .unwrap_or_else(|| cfg.languages.active.clone());
    LanguageRouter::new(&cfg.languages, &loaded)
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    mut cfg: Config,
    config_path: PathBuf,
    history_path: PathBuf,
    voices_path: PathBuf,
    mut history: VecDeque<HistoryEntry>,
    mut next_id: u64,
    mut voices: Vec<VoiceProfile>,
    mut voices_save_blocked: bool,
    startup_error: Option<String>,
    snapshot: Arc<Mutex<MeetingSnapshot>>,
    rx: mpsc::Receiver<EngineCmd>,
) {
    let mut temp_voices: Vec<VoiceProfile> = Vec::new();
    let mut store: Option<ModelStore> = ModelStore::load(&cfg).ok();
    let mut router = make_router(&cfg, store.as_ref());
    let pipeline = Pipeline::from_config(&cfg.pipeline);
    let mut speaker_model: Option<SpeakerModel> = if cfg.diarization.enabled {
        let path = cfg.models_dir().join(SPEAKER_MODEL_FILE);
        if path.exists() {
            SpeakerModel::load(&path).ok()
        } else {
            None
        }
    } else {
        None
    };

    update_idle_snapshot(
        &snapshot,
        &cfg,
        store.as_ref(),
        speaker_model.as_ref(),
        &voices,
        &history,
        startup_error,
    );

    loop {
        let Ok(cmd) = rx.recv() else {
            break;
        };

        match cmd {
            EngineCmd::Shutdown => break,
            EngineCmd::PushPcm(_) => {} // Ignored while idle
            EngineCmd::AddBookmark { reply, .. } => {
                let _ = reply.send(Err("not recording — start a meeting first".to_string()));
            }
            EngineCmd::StopMeeting { reply } => {
                let _ = reply.send(Ok(None));
            }
            EngineCmd::CancelMeeting { reply } => {
                let _ = reply.send(Ok(()));
            }
            EngineCmd::ReloadModels { reply } => {
                let voice_load = speaker::load_voices_checked(&voices_path);
                voices = voice_load.voices;
                voices_save_blocked = voice_load.save_blocked;
                let voice_err = voice_load.error;
                let res = match ModelStore::load(&cfg) {
                    Ok(loaded) => {
                        store = Some(loaded);
                        router = make_router(&cfg, store.as_ref());
                        if cfg.diarization.enabled && speaker_model.is_none() {
                            let sp = cfg.models_dir().join(SPEAKER_MODEL_FILE);
                            if sp.exists() {
                                speaker_model = SpeakerModel::load(&sp).ok();
                            }
                        }
                        if let Some(ve) = voice_err {
                            Err(ve)
                        } else {
                            Ok(())
                        }
                    }
                    Err(e) => Err(e),
                };
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::SetLanguageMode { mode, reply } => {
                let res = router.set_mode(&mode).map(|_| {
                    cfg.languages.mode = router.mode().to_string();
                    let _ = cfg.save(Some(&config_path));
                });
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::SetActiveLanguages { langs, reply } => {
                let cleaned: Vec<String> = langs
                    .into_iter()
                    .map(|l| l.trim().to_ascii_lowercase())
                    .filter(|l| !l.is_empty())
                    .collect();
                if cleaned.is_empty() {
                    let _ = reply.send(Err("at least one active language is required".to_string()));
                    continue;
                }
                cfg.languages.active = cleaned;
                if !cfg
                    .languages
                    .active
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case(&cfg.languages.default))
                {
                    cfg.languages.default = cfg.languages.active[0].clone();
                }
                let _ = cfg.save(Some(&config_path));
                let res = match ModelStore::load(&cfg) {
                    Ok(loaded) => {
                        store = Some(loaded);
                        router = make_router(&cfg, store.as_ref());
                        Ok(())
                    }
                    Err(e) => {
                        store = None;
                        router = make_router(&cfg, None);
                        Err(e)
                    }
                };
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::SetDiarization {
                enabled,
                threshold,
                reply,
            } => {
                cfg.diarization.enabled = enabled;
                if let Some(t) = threshold {
                    cfg.diarization.similarity_threshold = t.clamp(0.30, 0.75);
                }
                let _ = cfg.save(Some(&config_path));
                let res = if enabled {
                    if speaker_model.is_some() {
                        Ok(())
                    } else {
                        let sp = cfg.models_dir().join(SPEAKER_MODEL_FILE);
                        if sp.exists() {
                            match SpeakerModel::load(&sp) {
                                Ok(m) => {
                                    speaker_model = Some(m);
                                    Ok(())
                                }
                                Err(e) => Err(e),
                            }
                        } else {
                            Err(format!(
                                "WeSpeaker model ({SPEAKER_MODEL_FILE}) is not downloaded yet"
                            ))
                        }
                    }
                } else {
                    speaker_model = None; // Frees RAM immediately when disabled.
                    Ok(())
                };
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::SetVocabulary { phrases, reply } => {
                cfg.engine.context_phrases = phrases
                    .into_iter()
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                let _ = cfg.save(Some(&config_path));
                if let Some(st) = store.as_mut() {
                    st.set_context_phrases(cfg.engine.context_phrases.clone());
                }
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    None,
                );
                let _ = reply.send(Ok(()));
            }
            EngineCmd::SetAiPrompt { template, reply } => {
                cfg.ai.prompt_template = if template.trim().is_empty() {
                    ai::DEFAULT_PROMPT_TEMPLATE.to_string()
                } else {
                    template
                };
                let _ = cfg.save(Some(&config_path));
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    None,
                );
                let _ = reply.send(Ok(()));
            }
            EngineCmd::EnrollVoice {
                name,
                samples,
                temporary,
                reply,
            } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    let _ = reply.send(Err("voiceprint name cannot be empty".to_string()));
                    continue;
                }
                let res = (|| -> Result<Vec<VoiceProfileInfo>, String> {
                    if speaker_model.is_none() {
                        let sp = cfg.models_dir().join(SPEAKER_MODEL_FILE);
                        if !sp.exists() {
                            return Err(format!(
                                "download WeSpeaker model ({SPEAKER_MODEL_FILE}) first"
                            ));
                        }
                        speaker_model = Some(SpeakerModel::load(&sp)?);
                    }
                    let model = speaker_model.as_ref().unwrap();
                    let emb = model.embed(&samples)?;
                    if temporary {
                        speaker::upsert_voice(&mut temp_voices, trimmed, emb);
                    } else {
                        if voices_save_blocked {
                            return Err("voices.json is blocked due to an earlier read/quarantine error".to_string());
                        }
                        speaker::upsert_voice(&mut voices, trimmed, emb);
                        speaker::save_voices(&voices_path, &voices)?;
                    }
                    Ok(voices.iter().map(VoiceProfile::info).collect())
                })();
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::ClearTempVoices { reply } => {
                temp_voices.clear();
                let _ = reply.send(Ok(()));
            }
            EngineCmd::ImportVoicesJson { raw_json, reply } => {
                let res = (|| -> Result<Vec<VoiceProfileInfo>, String> {
                    let parsed = speaker::validate_voices_json(raw_json.as_bytes())?;
                    speaker::save_voices(&voices_path, &parsed)?;
                    voices = parsed;
                    voices_save_blocked = false;
                    Ok(voices.iter().map(VoiceProfile::info).collect())
                })();
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::DeleteVoice { name, reply } => {
                let res = if voices_save_blocked {
                    Err("voices.json is blocked due to an earlier read/quarantine error".to_string())
                } else {
                    let before = voices.len();
                    voices.retain(|v| !v.name.eq_ignore_ascii_case(name.trim()));
                    if voices.len() == before {
                        Err(format!("voiceprint '{name}' not found"))
                    } else {
                        speaker::save_voices(&voices_path, &voices)
                            .map(|_| voices.iter().map(VoiceProfile::info).collect())
                    }
                };
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::RenameSpeaker {
                id,
                from,
                to,
                learn_voice,
                reply,
            } => {
                let res = (|| -> Result<HistoryEntry, String> {
                    let from_t = from.trim();
                    let to_t = to.trim();
                    if from_t.is_empty() || to_t.is_empty() {
                        return Err("speaker names cannot be empty".to_string());
                    }
                    let entry = history
                        .iter_mut()
                        .find(|h| h.id == id)
                        .ok_or_else(|| format!("meeting #{id} not found"))?;
                    let old_text = entry.text.clone();
                    entry.text = speaker::rename_speaker_in_text(&entry.text, from_t, to_t);
                    if let Some(emb) = entry.speaker_embeddings.remove(from_t) {
                        if learn_voice && !voices_save_blocked {
                            speaker::upsert_voice(&mut voices, to_t, emb.clone());
                            let _ = speaker::save_voices(&voices_path, &voices);
                        }
                        entry.speaker_embeddings.insert(to_t.to_string(), emb);
                    }
                    if let Some(ref file) = entry.archive_file {
                        let _ = archive::rename_speaker_in_file_scoped(
                            &PathBuf::from(file),
                            entry.entry_uid.as_deref(),
                            id,
                            &old_text,
                            from_t,
                            to_t,
                        );
                    }
                    let updated = entry.clone();
                    let _ = archive::save_history(&history_path, &history);
                    Ok(updated)
                })();
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::BuildAiPrompt { id, reply } => {
                let res = history
                    .iter()
                    .find(|h| h.id == id)
                    .map(|h| {
                        ai::build_prompt_with_attachments(
                            &cfg.ai.prompt_template,
                            &h.text,
                            &h.attachments,
                            &h.lang,
                        )
                    })
                    .ok_or_else(|| format!("meeting #{id} not found"));
                let _ = reply.send(res);
            }
            EngineCmd::AttachImage {
                entry_id,
                source_path,
                title,
                comment,
                timestamp_secs,
                reply,
            } => {
                let res = (|| -> Result<MeetingAttachment, String> {
                    let Some(id) = entry_id else {
                        return Err("no active meeting (specify entry_id to attach to a saved meeting)".to_string());
                    };
                    let entry = history
                        .iter_mut()
                        .find(|h| h.id == id)
                        .ok_or_else(|| format!("meeting #{id} not found"))?;
                    let raw = fs::read(&source_path)
                        .map_err(|e| format!("failed reading image {source_path}: {e}"))?;
                    let att_dir = if let Some(ref d) = entry.attachments_dir {
                        PathBuf::from(d)
                    } else if let Some(ref f) = entry.archive_file {
                        attachments::attachments_dir_for_meeting(Path::new(f))
                    } else {
                        cfg.archive_dir().join(format!("meeting_{id}_attachments"))
                    };
                    let orig_name = Path::new(&source_path)
                        .file_name()
                        .and_then(|s| s.to_str());
                    let ts = timestamp_secs.unwrap_or(entry.duration_secs.max(0.0));
                    let att = attachments::store_attachment_bytes(
                        &att_dir,
                        &raw,
                        false,
                        None,
                        ts,
                        orig_name,
                        title.as_deref(),
                        comment.as_deref(),
                    )?;
                    entry.attachments_dir = Some(att_dir.to_string_lossy().into_owned());
                    entry.attachments.push(att.clone());
                    attachments::save_metadata(&att_dir, &entry.attachments)?;
                    entry.text = attachments::upsert_attachment_in_markdown_text(&entry.text, &att);
                    if let Some(ref f) = entry.archive_file
                        && let Ok(existing_md) = fs::read_to_string(f)
                    {
                        let updated_md =
                            attachments::upsert_attachment_in_markdown_text(&existing_md, &att);
                        let _ = archive::atomic_write_file(Path::new(f), &updated_md);
                    }
                    let _ = archive::save_history(&history_path, &history);
                    Ok(att)
                })();
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::UpdateAttachment {
                entry_id,
                attachment_id,
                patch,
                reply,
            } => {
                let res = (|| -> Result<MeetingAttachment, String> {
                    let id = entry_id.ok_or_else(|| "no active meeting".to_string())?;
                    let entry = history
                        .iter_mut()
                        .find(|h| h.id == id)
                        .ok_or_else(|| format!("meeting #{id} not found"))?;
                    let att = entry
                        .attachments
                        .iter_mut()
                        .find(|a| a.id == attachment_id)
                        .ok_or_else(|| format!("attachment '{attachment_id}' not found"))?;
                    attachments::apply_patch(att, &patch);
                    let updated = att.clone();
                    if let Some(ref d) = entry.attachments_dir {
                        attachments::save_metadata(Path::new(d), &entry.attachments)?;
                    }
                    entry.text =
                        attachments::upsert_attachment_in_markdown_text(&entry.text, &updated);
                    if let Some(ref f) = entry.archive_file
                        && let Ok(existing_md) = fs::read_to_string(f)
                    {
                        let updated_md =
                            attachments::upsert_attachment_in_markdown_text(&existing_md, &updated);
                        let _ = archive::atomic_write_file(Path::new(f), &updated_md);
                    }
                    let _ = archive::save_history(&history_path, &history);
                    Ok(updated)
                })();
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::RemoveAttachment {
                entry_id,
                attachment_id,
                reply,
            } => {
                let res = (|| -> Result<(), String> {
                    let id = entry_id.ok_or_else(|| "no active meeting".to_string())?;
                    let entry = history
                        .iter_mut()
                        .find(|h| h.id == id)
                        .ok_or_else(|| format!("meeting #{id} not found"))?;
                    let pos = entry
                        .attachments
                        .iter()
                        .position(|a| a.id == attachment_id)
                        .ok_or_else(|| format!("attachment '{attachment_id}' not found"))?;
                    let removed = entry.attachments.remove(pos);
                    if let Some(ref d) = entry.attachments_dir {
                        attachments::remove_attachment_files(Path::new(d), &removed);
                        let _ = attachments::save_metadata(Path::new(d), &entry.attachments);
                    }
                    entry.text = attachments::remove_attachment_from_markdown_text(
                        &entry.text,
                        &removed.relative_path,
                    );
                    if let Some(ref f) = entry.archive_file
                        && let Ok(existing_md) = fs::read_to_string(f)
                    {
                        let updated_md = attachments::remove_attachment_from_markdown_text(
                            &existing_md,
                            &removed.relative_path,
                        );
                        let _ = archive::atomic_write_file(Path::new(f), &updated_md);
                    }
                    let _ = archive::save_history(&history_path, &history);
                    Ok(())
                })();
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    res.as_ref().err().cloned(),
                );
                let _ = reply.send(res);
            }
            EngineCmd::DeleteMeeting {
                id,
                delete_file,
                reply,
            } => {
                let mut removed_file: Option<String> = None;
                history.retain(|h| {
                    if h.id == id {
                        removed_file = h.archive_file.clone();
                        false
                    } else {
                        true
                    }
                });
                if delete_file && let Some(path) = removed_file {
                    let _ = archive::remove_per_entry_file(&path, &cfg.archive_dir(), true);
                }
                let _ = archive::save_history(&history_path, &history);
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    None,
                );
                let _ = reply.send(Ok(()));
            }
            EngineCmd::StartMeeting {
                lang_override,
                reply,
            } => {
                let Some(ref loaded_store) = store else {
                    let _ = reply.send(Err(
                        "speech models are not downloaded/loaded yet".to_string(),
                    ));
                    continue;
                };
                let mut combined_voices = voices.clone();
                for tv in &temp_voices {
                    for proto in tv.prototypes() {
                        speaker::upsert_voice(&mut combined_voices, &tv.name, proto.to_vec());
                    }
                }
                let shutdown = run_active_meeting(
                    &cfg,
                    loaded_store,
                    &mut router,
                    &pipeline,
                    speaker_model.as_ref(),
                    &combined_voices,
                    &history_path,
                    &mut history,
                    &mut next_id,
                    &snapshot,
                    &rx,
                    lang_override.as_deref(),
                    reply,
                );
                temp_voices.clear();
                if shutdown {
                    break;
                }
                let err_keep = snapshot.lock().ok().and_then(|g| g.last_error.clone());
                update_idle_snapshot(
                    &snapshot,
                    &cfg,
                    store.as_ref(),
                    speaker_model.as_ref(),
                    &voices,
                    &history,
                    err_keep,
                );
            }
        }
    }
}

/// Runs a live meeting session until `StopMeeting`, `CancelMeeting`, or `Shutdown`.
/// Returns `true` if the worker loop should shut down.
#[allow(clippy::too_many_arguments)]
fn run_active_meeting(
    cfg: &Config,
    store: &ModelStore,
    router: &mut LanguageRouter,
    pipeline: &Pipeline,
    speaker_model: Option<&SpeakerModel>,
    voices: &[VoiceProfile],
    history_path: &Path,
    history: &mut VecDeque<HistoryEntry>,
    next_id: &mut u64,
    snapshot: &Arc<Mutex<MeetingSnapshot>>,
    rx: &mpsc::Receiver<EngineCmd>,
    lang_override: Option<&str>,
    start_reply: mpsc::Sender<Result<(), String>>,
) -> bool {
    let mut utt: Utterance<'_> = match store.begin_utterance(router, lang_override, Some(false)) {
        Ok(u) => u,
        Err(e) => {
            let _ = start_reply.send(Err(e));
            return false;
        }
    };

    let mut tracker = SpeakerTracker::with_profiles(
        cfg.diarization.similarity_threshold,
        cfg.diarization.max_speakers,
        1,
        voices,
    );
    let mut live_io_error: Option<String> = None;
    let mut live_writer: Option<LiveMeetingWriter> = match LiveMeetingWriter::open(cfg) {
        Ok(w) => w,
        Err(e) => {
            live_io_error = Some(e);
            None
        }
    };
    let mut turns: Vec<SpeakerTurn> = Vec::new();
    let mut total_samples: usize = 0;
    let mut detected_lang = String::new();
    let mut detected_conf: f32 = 0.0;
    let mut committed_turns_display = String::new();
    let mut partial_committed_fallback = String::new();
    let mut provisional_display = String::new();
    let mut live_attachments: Vec<MeetingAttachment> = Vec::new();
    let live_attachments_dir: Option<PathBuf> = live_writer.as_ref().map(|w| w.attachments_dir());
    let use_diar = cfg.diarization.enabled && speaker_model.is_some();

    let combine_display = |turns_disp: &str, fallback_comm: &str, has_spoken_turn: bool| -> String {
        if turns_disp.is_empty() {
            fallback_comm.to_string()
        } else if !fallback_comm.is_empty() && !has_spoken_turn {
            // Keep uncommitted/fallback spoken text visible alongside bookmarks!
            format!("{fallback_comm}\n\n{turns_disp}")
        } else {
            turns_disp.to_string()
        }
    };

    if let Ok(mut g) = snapshot.lock() {
        g.state = DictationState::Listening;
        g.audio_level = 0.0;
        g.elapsed_secs = 0.0;
        g.detected_lang.clear();
        g.detected_confidence = 0.0;
        g.committed_text.clear();
        g.provisional_text.clear();
        g.last_bookmark.clear();
        g.live_attachments.clear();
        g.live_attachments_dir = live_attachments_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        g.last_error = live_io_error.clone();
    }
    let _ = start_reply.send(Ok(()));

    let finalize_and_record = |utt: Utterance<'_>,
                               router: &mut LanguageRouter,
                               tracker: &mut SpeakerTracker,
                               turns: &mut Vec<SpeakerTurn>,
                               live_attachments: &mut Vec<MeetingAttachment>,
                               live_writer: &mut Option<LiveMeetingWriter>,
                               history: &mut VecDeque<HistoryEntry>,
                               next_id: &mut u64|
     -> Result<Option<HistoryEntry>, String> {
        let dur = utt.duration_secs();
        let fallback_lang = utt
            .locked_lang()
            .unwrap_or(&cfg.languages.default)
            .to_string();
        let mut finalize_errors: Vec<String> = Vec::new();
        let (final_lang, final_conf, total_dur, decode_ms, fallback_plain) =
            match utt.finish_for_meeting(router) {
                Ok(fin) => {
                    if !fin.trailing_words.is_empty() {
                        let start_secs = fin.trailing_words.first().map(|w| w.start).unwrap_or(dur);
                        let end_secs = fin.trailing_words.last().map(|w| w.end).unwrap_or(dur);
                        let trailing_text = join_words(&fin.trailing_words);
                        if !trailing_text.is_empty() {
                            let label = if use_diar
                                && let Some(sp_model) = speaker_model
                            {
                                let seg = fin.pcm_slice((start_secs - 0.10).max(0.0), end_secs + 0.10);
                                tracker.identify(sp_model, seg)
                            } else {
                                String::new()
                            };
                            if let Some(w) = live_writer.as_mut() {
                                let _ = w.append_turn(&label, &trailing_text);
                            }
                            turns.push(SpeakerTurn {
                                start_secs,
                                speaker: label,
                                lang: fin.transcript.lang.clone(),
                                text: trailing_text,
                                is_bookmark: false,
                            });
                        }
                    }
                    (
                        fin.transcript.lang,
                        fin.transcript.confidence,
                        fin.transcript.duration_secs,
                        fin.transcript.decode_ms,
                        fin.transcript.text,
                    )
                }
                Err(e) => {
                    finalize_errors.push(format!("finalize failed (preserving recorded turns): {e}"));
                    (fallback_lang, None, dur, 0, String::new())
                }
            };

        let final_text = if !turns.is_empty() || !live_attachments.is_empty() {
            turns.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
            if use_diar {
                speaker::format_turns_with_attachments(turns, live_attachments)
            } else {
                format_plain_turns_with_attachments(turns, live_attachments)
            }
        } else {
            let ctx = TranscriptContext {
                lang: final_lang.clone(),
                confidence: final_conf,
            };
            pipeline.run(fallback_plain, &ctx)
        };

        if final_text.trim().is_empty() && live_attachments.is_empty() {
            if let Some(w) = live_writer.take() {
                w.discard();
            }
            if !finalize_errors.is_empty() {
                return Err(finalize_errors.join("; "));
            }
            return Ok(None);
        }

        // Preserve live file path & add history entry immediately even if atomic rewrite fails!
        let att_dir_str = live_writer
            .as_ref()
            .filter(|_| !live_attachments.is_empty())
            .map(|w| w.attachments_dir().to_string_lossy().into_owned());
        if let Some(ref d) = att_dir_str {
            let _ = attachments::save_metadata(Path::new(d), live_attachments);
        }
        let saved_path = if let Some(w) = live_writer.take() {
            let fallback_path = w.path().to_path_buf();
            match w.finalize_with_text(&final_text) {
                Ok(p) => p,
                Err(e) => {
                    finalize_errors.push(format!("final save failed (live file kept): {e}"));
                    Some(fallback_path)
                }
            }
        } else {
            None
        };
        let id = *next_id;
        *next_id += 1;
        let anon_embs = tracker.export_anonymous_embeddings();
        let learnable_speakers: Vec<String> = anon_embs.keys().cloned().collect();
        let entry = HistoryEntry {
            id,
            entry_uid: Some(archive::generate_entry_uid()),
            timestamp_ms: now_ms(),
            lang: final_lang,
            confidence: final_conf,
            text: final_text,
            duration_secs: total_dur,
            decode_ms,
            starred: false,
            archive_file: saved_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            speaker_embeddings: anon_embs,
            learnable_speakers,
            attachments_dir: att_dir_str,
            attachments: std::mem::take(live_attachments),
            last_ai_attachments_fingerprint: None,
        };
        history.push_front(entry.clone());
        while history.len() > 50 {
            if let Some(idx) = history.iter().rposition(|e| !e.starred) {
                history.remove(idx);
            } else {
                break;
            }
        }
        if let Err(e) = archive::save_history(history_path, history) {
            finalize_errors.push(format!("saved meeting file but failed updating history: {e}"));
        }
        if !finalize_errors.is_empty() {
            return Err(finalize_errors.join("; "));
        }
        Ok(Some(entry))
    };

    loop {
        let Ok(cmd) = rx.recv() else {
            let _ = finalize_and_record(
                utt,
                router,
                &mut tracker,
                &mut turns,
                &mut live_attachments,
                &mut live_writer,
                history,
                next_id,
            );
            return true;
        };
        match cmd {
            EngineCmd::Shutdown => {
                let _ = finalize_and_record(
                    utt,
                    router,
                    &mut tracker,
                    &mut turns,
                    &mut live_attachments,
                    &mut live_writer,
                    history,
                    next_id,
                );
                return true;
            }
            EngineCmd::PushPcm(samples) => {
                total_samples += samples.len();
                let rms = wav::rms_level(&samples);
                let elapsed = total_samples as f32 / 16_000.0;

                match utt.push(router, &samples) {
                    Ok(step) => {
                        if let Some(dec) = step.lang_detected {
                            detected_lang = dec.lang;
                            detected_conf = dec.confidence.unwrap_or(0.0);
                        }
                        if !step.newly_committed.is_empty() {
                            let start_secs = step
                                .newly_committed
                                .first()
                                .map(|w| w.start)
                                .unwrap_or(elapsed);
                            let end_secs = step
                                .newly_committed
                                .last()
                                .map(|w| w.end)
                                .unwrap_or(start_secs);
                            let text = join_words(&step.newly_committed);
                            if !text.is_empty() {
                                let label = if use_diar
                                    && let Some(sp_model) = speaker_model
                                {
                                    let pad = 0.10_f32;
                                    let seg = utt.pcm_slice((start_secs - pad).max(0.0), end_secs + pad);
                                    tracker.identify(sp_model, seg)
                                } else {
                                    String::new()
                                };
                                if let Some(ref mut w) = live_writer
                                    && let Err(e) = w.append_turn(&label, &text)
                                {
                                    live_io_error = Some(e);
                                }
                                let prev_speaker = turns.last().filter(|t| !t.is_bookmark).map(|t| t.speaker.clone());
                                turns.push(SpeakerTurn {
                                    start_secs,
                                    speaker: label.clone(),
                                    lang: utt
                                        .locked_lang()
                                        .unwrap_or(&cfg.languages.default)
                                        .to_string(),
                                    text: text.clone(),
                                    is_bookmark: false,
                                });
                                // Incremental display append (O(1) per commit instead of rebuilding all turns!).
                                append_turn_to_display(
                                    &mut committed_turns_display,
                                    use_diar,
                                    prev_speaker.as_deref(),
                                    &label,
                                    &text,
                                );
                                partial_committed_fallback.clear();
                                utt.trim_before_secs((end_secs - 5.0).max(0.0));
                            }
                        }
                        if let Some(p) = step.partial {
                            provisional_display = [p.open, p.tail]
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ");
                            if !turns.iter().any(|t| !t.is_bookmark) && !p.committed.is_empty() {
                                partial_committed_fallback = p.committed;
                            }
                        }
                    }
                    Err(e) => {
                        // Never silently ignore ASR push errors: save captured content, stop, and surface error!
                        let err_msg = format!("Transcription error (saving captured transcript): {e}");
                        let _ = finalize_and_record(
                            utt,
                            router,
                            &mut tracker,
                            &mut turns,
                            &mut live_attachments,
                            &mut live_writer,
                            history,
                            next_id,
                        );
                        if let Ok(mut g) = snapshot.lock() {
                            g.state = DictationState::Idle;
                            g.last_error = Some(err_msg);
                        }
                        return false;
                    }
                }

                let has_spoken = turns.iter().any(|t| !t.is_bookmark);
                let combined =
                    combine_display(&committed_turns_display, &partial_committed_fallback, has_spoken);
                if let Ok(mut g) = snapshot.lock() {
                    g.audio_level = rms;
                    g.elapsed_secs = elapsed;
                    g.detected_lang = detected_lang.clone();
                    g.detected_confidence = detected_conf;
                    g.committed_text = combined;
                    g.provisional_text = provisional_display.clone();
                    if live_io_error.is_some() {
                        g.last_error = live_io_error.clone();
                    }
                }
            }
            EngineCmd::AddBookmark { note, reply } => {
                let ts = total_samples as f32 / 16_000.0;
                let trimmed = note.trim().to_string();
                let label = if trimmed.is_empty() {
                    "Highlight".to_string()
                } else {
                    trimmed.clone()
                };
                let formatted = format!("★ [{}] {label}", speaker::format_mmss(ts));
                if let Some(ref mut w) = live_writer
                    && let Err(e) = w.append_bookmark(ts, &label)
                {
                    live_io_error = Some(e);
                }
                turns.push(SpeakerTurn {
                    start_secs: ts,
                    speaker: String::new(),
                    lang: String::new(),
                    text: label.clone(),
                    is_bookmark: true,
                });
                if !committed_turns_display.is_empty() {
                    committed_turns_display.push_str("\n\n");
                }
                committed_turns_display
                    .push_str(&format!("> ★ [{}] {label}", speaker::format_mmss(ts)));
                let has_spoken = turns.iter().any(|t| !t.is_bookmark);
                let combined =
                    combine_display(&committed_turns_display, &partial_committed_fallback, has_spoken);
                if let Ok(mut g) = snapshot.lock() {
                    g.last_bookmark = formatted.clone();
                    g.committed_text = combined;
                    if live_io_error.is_some() {
                        g.last_error = live_io_error.clone();
                    }
                }
                let _ = reply.send(Ok(formatted));
            }
            EngineCmd::AttachImage {
                entry_id,
                source_path,
                title,
                comment,
                timestamp_secs,
                reply,
            } => {
                let res = (|| -> Result<MeetingAttachment, String> {
                    if entry_id.is_some() {
                        return Err("stop active meeting before attaching to a past meeting".to_string());
                    }
                    let att_dir = live_attachments_dir
                        .as_ref()
                        .ok_or_else(|| "live meeting archive unavailable".to_string())?;
                    let raw = fs::read(&source_path)
                        .map_err(|e| format!("failed reading image {source_path}: {e}"))?;
                    let orig_name = Path::new(&source_path)
                        .file_name()
                        .and_then(|s| s.to_str());
                    let ts = timestamp_secs.unwrap_or(total_samples as f32 / 16_000.0);
                    let att = attachments::store_attachment_bytes(
                        att_dir,
                        &raw,
                        false,
                        None,
                        ts,
                        orig_name,
                        title.as_deref(),
                        comment.as_deref(),
                    )?;
                    if let Some(ref mut w) = live_writer
                        && let Err(e) = w.append_attachment(&att)
                    {
                        live_io_error = Some(e);
                    }
                    live_attachments.push(att.clone());
                    let _ = attachments::save_metadata(att_dir, &live_attachments);
                    if !committed_turns_display.is_empty() {
                        committed_turns_display.push_str("\n\n");
                    }
                    committed_turns_display.push_str(&format!(
                        "> 📎 [{}] {}",
                        speaker::format_mmss(att.timestamp_secs),
                        att.title
                    ));
                    let has_spoken = turns.iter().any(|t| !t.is_bookmark);
                    let combined = combine_display(
                        &committed_turns_display,
                        &partial_committed_fallback,
                        has_spoken,
                    );
                    if let Ok(mut g) = snapshot.lock() {
                        g.live_attachments = live_attachments.clone();
                        g.committed_text = combined;
                    }
                    Ok(att)
                })();
                let _ = reply.send(res);
            }
            EngineCmd::UpdateAttachment {
                entry_id,
                attachment_id,
                patch,
                reply,
            } => {
                let res = (|| -> Result<MeetingAttachment, String> {
                    if entry_id.is_some() {
                        return Err("stop active meeting before editing past attachments".to_string());
                    }
                    let att = live_attachments
                        .iter_mut()
                        .find(|a| a.id == attachment_id)
                        .ok_or_else(|| format!("attachment '{attachment_id}' not found"))?;
                    attachments::apply_patch(att, &patch);
                    let updated = att.clone();
                    if let Some(ref att_dir) = live_attachments_dir {
                        let _ = attachments::save_metadata(att_dir, &live_attachments);
                    }
                    if let Ok(mut g) = snapshot.lock() {
                        g.live_attachments = live_attachments.clone();
                    }
                    Ok(updated)
                })();
                let _ = reply.send(res);
            }
            EngineCmd::RemoveAttachment {
                entry_id,
                attachment_id,
                reply,
            } => {
                let res = (|| -> Result<(), String> {
                    if entry_id.is_some() {
                        return Err("stop active meeting before removing past attachments".to_string());
                    }
                    let pos = live_attachments
                        .iter()
                        .position(|a| a.id == attachment_id)
                        .ok_or_else(|| format!("attachment '{attachment_id}' not found"))?;
                    let removed = live_attachments.remove(pos);
                    if let Some(ref att_dir) = live_attachments_dir {
                        attachments::remove_attachment_files(att_dir, &removed);
                        let _ = attachments::save_metadata(att_dir, &live_attachments);
                    }
                    if let Ok(mut g) = snapshot.lock() {
                        g.live_attachments = live_attachments.clone();
                    }
                    Ok(())
                })();
                let _ = reply.send(res);
            }
            EngineCmd::CancelMeeting { reply } => {
                if let Some(w) = live_writer.take() {
                    w.discard();
                }
                live_attachments.clear();
                let _ = reply.send(Ok(()));
                return false;
            }
            EngineCmd::StopMeeting { reply } => {
                if let Ok(mut g) = snapshot.lock() {
                    g.state = DictationState::Finalizing;
                }
                let out = finalize_and_record(
                    utt,
                    router,
                    &mut tracker,
                    &mut turns,
                    &mut live_attachments,
                    &mut live_writer,
                    history,
                    next_id,
                );
                if let Err(ref e) = out
                    && let Ok(mut g) = snapshot.lock()
                {
                    g.last_error = Some(e.clone());
                }
                let _ = reply.send(out);
                return false;
            }
            EngineCmd::StartMeeting { reply, .. } => {
                let _ = reply.send(Err("meeting is already recording".to_string()));
            }
            EngineCmd::ReloadModels { reply }
            | EngineCmd::SetLanguageMode { reply, .. }
            | EngineCmd::SetActiveLanguages { reply, .. }
            | EngineCmd::SetDiarization { reply, .. }
            | EngineCmd::SetVocabulary { reply, .. }
            | EngineCmd::SetAiPrompt { reply, .. }
            | EngineCmd::DeleteMeeting { reply, .. }
            | EngineCmd::ClearTempVoices { reply } => {
                let _ = reply.send(Err(
                    "stop the active meeting before changing settings".to_string(),
                ));
            }
            EngineCmd::EnrollVoice { reply, .. }
            | EngineCmd::ImportVoicesJson { reply, .. }
            | EngineCmd::DeleteVoice { reply, .. } => {
                let _ = reply.send(Err(
                    "stop the active meeting before modifying voiceprints".to_string(),
                ));
            }
            EngineCmd::RenameSpeaker { reply, .. } => {
                let _ = reply.send(Err(
                    "stop the active meeting before renaming speakers".to_string(),
                ));
            }
            EngineCmd::BuildAiPrompt { id, reply } => {
                let res = history
                    .iter()
                    .find(|h| h.id == id)
                    .map(|h| {
                        ai::build_prompt_with_attachments(
                            &cfg.ai.prompt_template,
                            &h.text,
                            &h.attachments,
                            &h.lang,
                        )
                    })
                    .ok_or_else(|| format!("meeting #{id} not found"));
                let _ = reply.send(res);
            }
        }
    }
}

fn append_turn_to_display(
    display: &mut String,
    use_diar: bool,
    prev_speaker: Option<&str>,
    speaker: &str,
    text: &str,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if use_diar && !speaker.is_empty() {
        if prev_speaker == Some(speaker) && !display.is_empty() {
            display.push(' ');
            display.push_str(trimmed);
        } else {
            if !display.is_empty() {
                display.push_str("\n\n");
            }
            display.push_str(&format!("**{speaker}:** {trimmed}"));
        }
    } else {
        if !display.is_empty() {
            if display.ends_with('\n') || prev_speaker.is_none() {
                display.push_str("\n\n");
            } else {
                display.push(' ');
            }
        }
        display.push_str(trimmed);
    }
}

fn format_plain_turns_with_attachments(
    turns: &[SpeakerTurn],
    attachments: &[MeetingAttachment],
) -> String {
    enum Item<'a> {
        Turn(&'a SpeakerTurn, usize),
        Attachment(&'a MeetingAttachment, usize),
    }
    let mut timeline: Vec<Item<'_>> = Vec::with_capacity(turns.len() + attachments.len());
    for (i, t) in turns.iter().enumerate() {
        timeline.push(Item::Turn(t, i));
    }
    for (i, a) in attachments.iter().enumerate() {
        timeline.push(Item::Attachment(a, i));
    }
    timeline.sort_by(|lhs, rhs| {
        let (lt, lk, li) = match lhs {
            Item::Turn(t, i) => (t.start_secs, 0u8, *i),
            Item::Attachment(a, i) => (a.timestamp_secs, 1u8, *i),
        };
        let (rt, rk, ri) = match rhs {
            Item::Turn(t, i) => (t.start_secs, 0u8, *i),
            Item::Attachment(a, i) => (a.timestamp_secs, 1u8, *i),
        };
        lt.total_cmp(&rt).then(lk.cmp(&rk)).then(li.cmp(&ri))
    });

    let mut blocks: Vec<String> = Vec::new();
    let mut current_para = String::new();
    for item in timeline {
        match item {
            Item::Attachment(att, _) => {
                if !current_para.is_empty() {
                    blocks.push(std::mem::take(&mut current_para));
                }
                blocks.push(attachments::format_attachment_markdown(att));
            }
            Item::Turn(t, _) => {
                if t.is_bookmark {
                    if !current_para.is_empty() {
                        blocks.push(std::mem::take(&mut current_para));
                    }
                    let ts = speaker::format_mmss(t.start_secs);
                    let note = t.text.trim();
                    if note.is_empty() {
                        blocks.push(format!("> ★ [{ts}] Highlight"));
                    } else {
                        blocks.push(format!("> ★ [{ts}] {note}"));
                    }
                    continue;
                }
                let text = t.text.trim();
                if text.is_empty() {
                    continue;
                }
                if !current_para.is_empty() {
                    current_para.push(' ');
                }
                current_para.push_str(text);
            }
        }
    }
    if !current_para.is_empty() {
        blocks.push(current_para);
    }
    blocks.join("\n\n")
}

#[allow(clippy::too_many_arguments)]
fn update_idle_snapshot(
    snapshot: &Arc<Mutex<MeetingSnapshot>>,
    cfg: &Config,
    store: Option<&ModelStore>,
    speaker_model: Option<&SpeakerModel>,
    voices: &[VoiceProfile],
    history: &VecDeque<HistoryEntry>,
    last_error: Option<String>,
) {
    let next = build_snapshot(
        DictationState::Idle,
        cfg,
        store,
        speaker_model,
        voices,
        history,
        "",
        0.0,
        0.0,
        0.0,
        "",
        "",
        "",
        last_error,
    );
    if let Ok(mut g) = snapshot.lock() {
        *g = next;
    }
}

#[allow(clippy::too_many_arguments)]
fn build_snapshot(
    state: DictationState,
    cfg: &Config,
    store: Option<&ModelStore>,
    speaker_model: Option<&SpeakerModel>,
    voices: &[VoiceProfile],
    history: &VecDeque<HistoryEntry>,
    detected_lang: &str,
    detected_confidence: f32,
    audio_level: f32,
    elapsed_secs: f32,
    committed_text: &str,
    provisional_text: &str,
    last_bookmark: &str,
    last_error: Option<String>,
) -> MeetingSnapshot {
    let models_dir = cfg.models_dir();
    let catalog: Vec<CatalogEntry> = LANG_CATALOG
        .iter()
        .map(|meta| CatalogEntry {
            code: meta.code.to_string(),
            name: meta.name.to_string(),
            native: meta.native.to_string(),
            pack: meta.pack.to_string(),
            downloaded: models_dir.join(meta.pack).exists(),
            active: cfg
                .languages
                .active
                .iter()
                .any(|a| a.eq_ignore_ascii_case(meta.code)),
            url: Some(models::hf_gz_url(meta.pack)),
            sha256: models::pinned_sha256(meta.pack).map(str::to_string),
        })
        .collect();

    let core_files = vec![
        ModelFileSpec {
            filename: VAD_FILE.to_string(),
            url: models::hf_gz_url(VAD_FILE),
            gzipped: true,
            downloaded: models_dir.join(VAD_FILE).exists(),
            kind: "vad".to_string(),
            sha256: models::pinned_sha256(VAD_FILE).map(str::to_string),
        },
        ModelFileSpec {
            filename: LID_FILE.to_string(),
            url: models::hf_gz_url(LID_FILE),
            gzipped: true,
            downloaded: models_dir.join(LID_FILE).exists(),
            kind: "lid".to_string(),
            sha256: models::pinned_sha256(LID_FILE).map(str::to_string),
        },
        ModelFileSpec {
            filename: SPEAKER_MODEL_FILE.to_string(),
            url: SPEAKER_MODEL_URL.to_string(),
            gzipped: false,
            downloaded: models_dir.join(SPEAKER_MODEL_FILE).exists(),
            kind: "speaker".to_string(),
            sha256: models::pinned_sha256(SPEAKER_MODEL_FILE).map(str::to_string),
        },
    ];

    let loaded_languages = store
        .map(|s| s.loaded_languages().to_vec())
        .unwrap_or_default();

    MeetingSnapshot {
        state,
        models_ready: store.is_some(),
        models_loading: false,
        language_mode: cfg.languages.mode.clone(),
        active_languages: cfg.languages.active.clone(),
        loaded_languages,
        lid_enabled: store.is_some_and(ModelStore::lid_enabled),
        detected_lang: detected_lang.to_string(),
        detected_confidence,
        audio_level,
        elapsed_secs,
        committed_text: committed_text.to_string(),
        provisional_text: provisional_text.to_string(),
        last_bookmark: last_bookmark.to_string(),
        diarization_enabled: cfg.diarization.enabled,
        speaker_threshold: cfg.diarization.similarity_threshold,
        speaker_model_downloaded: models_dir.join(SPEAKER_MODEL_FILE).exists(),
        speaker_model_loaded: speaker_model.is_some(),
        voices: voices.iter().map(VoiceProfile::info).collect(),
        context_phrases: cfg.engine.context_phrases.clone(),
        ai_prompt_template: cfg.ai.prompt_template.clone(),
        catalog,
        core_files,
        history: history.iter().map(HistoryEntry::sanitized_for_wire).collect(),
        live_attachments: Vec::new(),
        live_attachments_dir: None,
        last_error,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn meeting_engine_end_to_end_with_bookmarks_rename_and_ai_prompt() {
        let models_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        let wav_path = Path::new("/usr/share/sounds/alsa/Front_Center.wav");
        if !models_dir.join(VAD_FILE).exists() || !wav_path.exists() {
            return;
        }
        let samples = wav::read_wav_16k_mono(wav_path).expect("read wav");
        let tmp = std::env::temp_dir().join(format!("td-meeting-test-{}", now_ms()));
        let engine = MeetingEngine::new(tmp.clone(), models_dir).expect("init meeting engine");
        engine.reload_models().expect("load models");

        assert!(engine.snapshot().models_ready);
        if engine.snapshot().speaker_model_downloaded {
            engine
                .set_diarization(true, Some(0.45))
                .expect("enable diarization");
        }
        engine
            .start_meeting(Some("en".to_string()))
            .expect("start meeting");
        for chunk in samples.chunks(1600) {
            engine.push_pcm(chunk.to_vec());
        }
        engine.push_pcm(vec![0.0; 16_000]);
        let bm = engine
            .add_bookmark("Important decision".to_string())
            .expect("bookmark");
        assert!(bm.contains("Important decision"));

        let entry = engine
            .stop_meeting()
            .expect("stop meeting")
            .expect("expected finalized meeting entry");
        assert!(entry.text.contains("Important decision"));
        let md_path = PathBuf::from(entry.archive_file.as_ref().expect("archive_file"));
        assert!(md_path.exists());

        if entry.text.contains("**Speaker 1:**") {
            let renamed = engine
                .rename_speaker(entry.id, "Speaker 1".to_string(), "Alice".to_string(), true)
                .expect("rename");
            assert!(renamed.text.contains("**Alice:**"));
            assert!(
                engine
                    .snapshot()
                    .voices
                    .iter()
                    .any(|v| v.name == "Alice" && v.prototypes_count >= 1)
            );
            let disk = fs::read_to_string(&md_path).expect("read saved md");
            assert!(disk.contains("**Alice:**"));
        }

        let prompt = engine.build_ai_prompt(entry.id).expect("ai prompt");
        assert!(prompt.contains("Important decision"));

        drop(engine);
        let _ = fs::remove_dir_all(&tmp);
    }
}
