use crate::ai::AiCleanupVariant;
use crate::attachments::{AttachmentPatch, MeetingAttachment};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Protocol version included in daemon status for forward-compatible clients/widgets.
pub const PROTOCOL_VERSION: u32 = 3;

/// Commands sent from CLI, KDE shortcuts, widgets, or scripts over Unix socket or WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Authenticate a localhost WebSocket client using the 0600 per-start runtime token.
    Auth { token: String },
    Start {
        #[serde(default)]
        lang: Option<String>,
        #[serde(default)]
        auto_stop: Option<bool>,
    },
    Stop,
    Toggle {
        #[serde(default)]
        lang: Option<String>,
        #[serde(default)]
        auto_stop: Option<bool>,
    },
    Cancel,
    /// Insert a live timestamped highlight/bookmark into the active recording (`> ★ [MM:SS] note`).
    Bookmark {
        #[serde(default)]
        note: Option<String>,
    },
    SetLang { mode: String },
    CycleLang,
    AddLanguage { code: String },
    RemoveLanguage { code: String },
    Copy { text: String },
    SetOutput { mode: String },
    UpdateSettings { patch: SettingsPatch },
    SetVocabulary { phrases: Vec<String> },
    /// Rename a speaker label (e.g. `Speaker 2` -> `Matti`) in history and its saved Markdown file.
    /// When `learn_voice` is true and an embedding was saved for `from`, also updates `voices.json`.
    RenameSpeaker {
        id: u64,
        from: String,
        to: String,
        #[serde(default)]
        learn_voice: bool,
    },
    /// Start a ~5-second voiceprint enrollment recording for `name` (requires WeSpeaker model).
    EnrollVoice { name: String },
    /// Delete a saved named voiceprint.
    DeleteVoice { name: String },
    /// Copy a history entry wrapped in the configured AI cleanup prompt to the clipboard.
    CopyAiPrompt { id: u64 },
    /// Run the configured `ai.cleanup_command` on a history entry in the background and save `_cleaned.md`.
    CleanWithAi { id: u64 },
    /// Cancel an in-flight AI cleanup command.
    CancelAiCleanup,
    /// Save (and optionally copy) a user-selected cleaned variant independently without overwriting previous files.
    SaveAiResult {
        id: u64,
        label: String,
        text: String,
        #[serde(default)]
        copy: bool,
    },
    /// Capture a region screenshot via KDE Spectacle and attach it to the active meeting (`entry_id: None`)
    /// or to a completed meeting in history (`entry_id: Some(id)`).
    CaptureScreenshot {
        #[serde(default)]
        entry_id: Option<u64>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        comment: Option<String>,
    },
    /// Attach one or more image files from disk (when `paths` is empty on Linux desktop, opens native file picker).
    AttachImages {
        #[serde(default)]
        entry_id: Option<u64>,
        #[serde(default)]
        paths: Vec<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        timestamp_secs: Option<f32>,
    },
    /// Paste an image directly from the Wayland clipboard as a meeting attachment.
    PasteClipboardImage {
        #[serde(default)]
        entry_id: Option<u64>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        timestamp_secs: Option<f32>,
    },
    /// Edit an attachment's title, comment, timestamp, AI inclusion toggle, or reviewed visual analysis.
    UpdateAttachment {
        #[serde(default)]
        entry_id: Option<u64>,
        attachment_id: String,
        patch: AttachmentPatch,
    },
    /// Remove an archived attachment from a meeting (never deletes original user source files).
    RemoveAttachment {
        #[serde(default)]
        entry_id: Option<u64>,
        attachment_id: String,
    },
    /// Run (or re-run when `force: true`) local `Qwen3-VL-8B-Vision` analysis on a single attachment.
    AnalyzeAttachment {
        #[serde(default)]
        entry_id: Option<u64>,
        attachment_id: String,
        #[serde(default)]
        force: bool,
    },
    /// Import a portable meeting bundle (`.zip` or exported directory from Android/mobile) into the desktop archive.
    ImportMeetingBundle {
        bundle_path: String,
    },
    DeleteHistory {
        id: u64,
        /// When true, also delete the entry's archived `.md` file, its `_attachments/` folder,
        /// and any sibling `_cleaned*.md` / `_compare*.md` files. When false, only remove the
        /// entry from the Recent Dictations list and keep all files on disk.
        #[serde(default, alias = "delete_cleaned")]
        delete_files: bool,
    },
    ToggleStar { id: u64 },
    ClearHistory,
    Status,
    Subscribe,
    Shutdown,
}

/// Partial live settings update sent from GUI settings screen or CLI.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SettingsPatch {
    pub archive_enabled: Option<bool>,
    pub archive_dir: Option<String>,
    pub archive_layout: Option<String>,
    pub archive_min_chars: Option<usize>,
    pub persist_history: Option<bool>,
    pub chimes_enabled: Option<bool>,
    pub chimes_volume: Option<f32>,
    pub portal_shortcuts_enabled: Option<bool>,
    pub restore_clipboard: Option<bool>,
    pub auto_stop_on_eou: Option<bool>,
    pub trailing_space: Option<bool>,
    pub audio_source: Option<String>,
    pub diarization_enabled: Option<bool>,
    pub meeting_mode: Option<bool>,
    pub speaker_threshold: Option<f32>,
    pub owner_voice: Option<String>,
    pub auto_adapt_owner: Option<bool>,
    pub ai_prompt_template: Option<String>,
    pub ai_cleanup_command: Option<String>,
    pub auto_analyze_live: Option<bool>,
}

/// Summary of an enrolled named voiceprint exposed to GUI/CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceProfileInfo {
    pub name: String,
    pub samples_count: usize,
    #[serde(default)]
    pub prototypes_count: usize,
}

/// Full live settings snapshot exposed to GUI widgets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonSettings {
    pub archive_enabled: bool,
    pub archive_dir: String,
    pub archive_layout: String,
    pub archive_min_chars: usize,
    pub persist_history: bool,
    pub chimes_enabled: bool,
    pub chimes_volume: f32,
    pub portal_shortcuts_enabled: bool,
    pub portal_shortcuts_active: bool,
    pub portal_shortcuts_error: Option<String>,
    pub restore_clipboard: bool,
    pub auto_stop_on_eou: bool,
    pub trailing_space: bool,
    pub audio_source: String,
    pub diarization_enabled: bool,
    pub meeting_mode: bool,
    pub speaker_threshold: f32,
    pub speaker_model_downloaded: bool,
    pub speaker_model_loaded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_voice: Option<String>,
    #[serde(default)]
    pub auto_adapt_owner: bool,
    pub ai_prompt_template: String,
    pub ai_cleanup_command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_helper_path: Option<String>,
    #[serde(default)]
    pub vision_model: String,
    #[serde(default)]
    pub auto_analyze_live: bool,
    #[serde(default)]
    pub enrolled_voices: Vec<VoiceProfileInfo>,
    pub context_phrases: Vec<String>,
    #[serde(default = "default_history_limit")]
    pub history_limit: usize,
    #[serde(default)]
    pub meeting_max_secs: f32,
}

fn default_history_limit() -> usize {
    20
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Ok {
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<Box<DaemonStatus>>,
    },
    Error {
        error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationState {
    Idle,
    Listening,
    Finalizing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: u64,
    /// Cross-restart unique identifier stored in daily Markdown markers (`<!-- tiny-dictate-entry:{uid} -->`)
    /// so speaker renames never collide after history clears or restarts with `persist_history = false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_uid: Option<String>,
    pub timestamp_ms: u64,
    pub lang: String,
    pub confidence: Option<f32>,
    pub text: String,
    pub duration_secs: f32,
    pub decode_ms: u64,
    #[serde(default)]
    pub starred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_file: Option<String>,
    /// Anonymous speaker cluster embeddings from this meeting (`Speaker 1` -> 256-D vector)
    /// enabling 1-click Rename-to-Learn voiceprint adaptation. Persisted locally in `history.jsonl`
    /// only; stripped from wire `Status` / `HistoryUpdated` payloads via `sanitized_for_wire()`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub speaker_embeddings: BTreeMap<String, Vec<f32>>,
    /// Names of speakers in this entry whose voiceprints can be learned on rename.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub learnable_speakers: Vec<String>,
    /// Sibling attachment directory path (`<stem>_attachments`) when this meeting has attachments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments_dir: Option<String>,
    /// Attached screenshots, slides, document photos, and their cached/reviewed visual analyses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MeetingAttachment>,
    /// Fingerprint of included attachments at the time the last AI summary was generated,
    /// enabling staleness detection when attachments are later added, edited, toggled, or removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ai_attachments_fingerprint: Option<String>,
}

impl HistoryEntry {
    /// Returns a wire-safe copy with raw 256-D `speaker_embeddings` stripped and
    /// `learnable_speakers` populated so UI clients can show Rename-to-Learn without
    /// exposing biometric vectors over IPC/WebSocket.
    pub fn sanitized_for_wire(&self) -> Self {
        let mut out = self.clone();
        if !out.speaker_embeddings.is_empty() {
            out.learnable_speakers = out.speaker_embeddings.keys().cloned().collect();
            out.speaker_embeddings.clear();
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub code: String,
    pub name: String,
    pub native: String,
    pub pack: String,
    pub downloaded: bool,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub protocol: u32,
    pub state: DictationState,
    pub language_mode: String,
    pub active_languages: Vec<String>,
    pub loaded_languages: Vec<String>,
    pub last_detected_lang: Option<String>,
    pub lid_enabled: bool,
    pub output_mode: String,
    pub output_preset: String,
    pub settings: DaemonSettings,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub catalog: Vec<CatalogEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_warning: Option<String>,
    /// Attachments captured in the currently active live meeting session (empty when idle).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_attachments: Vec<MeetingAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_attachments_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DaemonEvent {
    StateChanged {
        state: DictationState,
        language_mode: String,
    },
    LanguageModeChanged {
        mode: String,
    },
    LanguagesChanged {
        mode: String,
        active_languages: Vec<String>,
        loaded_languages: Vec<String>,
        lid_enabled: bool,
        catalog: Vec<CatalogEntry>,
    },
    OutputModeChanged {
        output_mode: String,
        output_preset: String,
    },
    SettingsChanged {
        settings: DaemonSettings,
    },
    HistoryUpdated {
        history: Vec<HistoryEntry>,
    },
    VoicesChanged {
        voices: Vec<VoiceProfileInfo>,
    },
    VoiceEnrollStatus {
        active: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        progress_secs: f32,
        done: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    BookmarkAdded {
        timestamp_secs: f32,
        note: String,
    },
    AttachmentsUpdated {
        #[serde(skip_serializing_if = "Option::is_none")]
        entry_id: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        attachments_dir: Option<String>,
        attachments: Vec<MeetingAttachment>,
    },
    AiCleanupProgress {
        id: u64,
        stage: String,
        message: String,
        current: usize,
        total: usize,
    },
    AiCleanupFinished {
        id: u64,
        cleaned_text: String,
        #[serde(default)]
        variants: Vec<AiCleanupVariant>,
        #[serde(default)]
        is_comparison: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vision_duration_secs: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        saved_file: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    AiResultSaved {
        id: u64,
        label: String,
        saved_file: String,
        copied: bool,
    },
    ModelDownloadProgress {
        code: String,
        pack: String,
        percent: u8,
        done: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    LanguageDetected {
        lang: String,
        confidence: f32,
        stage: String,
    },
    AudioLevel {
        rms: f32,
    },
    Partial {
        lang: String,
        committed: String,
        open: String,
        tail: String,
    },
    Final {
        id: u64,
        timestamp_ms: u64,
        lang: String,
        confidence: Option<f32>,
        text: String,
        duration_secs: f32,
        decode_ms: u64,
        starred: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        archive_file: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        learnable_speakers: Vec<String>,
    },
    HistoryCleared,
    Cancelled,
    Notice {
        message: String,
    },
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_cleanup_finished_is_comparison_defaults_false_for_legacy_json() {
        let legacy = r#"{"event":"ai_cleanup_finished","id":7,"cleaned_text":"ok","warnings":["Vision VRAM notice"]}"#;
        let ev: DaemonEvent = serde_json::from_str(legacy).expect("deserialize legacy event");
        match ev {
            DaemonEvent::AiCleanupFinished {
                id,
                is_comparison,
                warnings,
                ..
            } => {
                assert_eq!(id, 7);
                assert!(!is_comparison);
                assert_eq!(warnings, vec!["Vision VRAM notice"]);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let cmp_json = serde_json::to_string(&DaemonEvent::AiCleanupFinished {
            id: 8,
            cleaned_text: "ok".to_string(),
            variants: Vec::new(),
            is_comparison: true,
            warnings: vec!["model failed".to_string()],
            vision_duration_secs: None,
            saved_file: None,
            error: None,
        })
        .unwrap();
        let ev2: DaemonEvent = serde_json::from_str(&cmp_json).unwrap();
        match ev2 {
            DaemonEvent::AiCleanupFinished { is_comparison, .. } => assert!(is_comparison),
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn delete_history_command_supports_delete_files_and_legacy_alias() {
        let keep: Command =
            serde_json::from_str(r#"{"cmd":"delete_history","id":1}"#).unwrap();
        assert!(matches!(keep, Command::DeleteHistory { id: 1, delete_files: false }));

        let del: Command =
            serde_json::from_str(r#"{"cmd":"delete_history","id":2,"delete_files":true}"#).unwrap();
        assert!(matches!(del, Command::DeleteHistory { id: 2, delete_files: true }));

        let legacy: Command =
            serde_json::from_str(r#"{"cmd":"delete_history","id":3,"delete_cleaned":true}"#)
                .unwrap();
        assert!(matches!(legacy, Command::DeleteHistory { id: 3, delete_files: true }));

        let notice_json = serde_json::to_string(&DaemonEvent::Notice {
            message: "Deleted history entry 1 and its files. Older AI copies were kept.".to_string(),
        })
        .unwrap();
        assert!(notice_json.contains(r#""event":"notice""#));
        let parsed: DaemonEvent = serde_json::from_str(&notice_json).unwrap();
        assert!(matches!(parsed, DaemonEvent::Notice { .. }));
    }
}
