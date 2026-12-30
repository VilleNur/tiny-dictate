use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Top-level configuration loaded from `~/.config/tiny-dictate/config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub languages: LanguagesConfig,
    pub audio: AudioConfig,
    pub engine: EngineConfig,
    pub output: OutputConfig,
    pub archive: ArchiveConfig,
    pub diarization: DiarizationConfig,
    pub ai: AiConfig,
    pub shortcuts: ShortcutsConfig,
    pub pipeline: PipelineConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// Custom Unix socket path (defaults to `$XDG_RUNTIME_DIR/tiny-dictate.sock`).
    pub socket_path: Option<PathBuf>,
    /// Custom model directory (defaults to `$XDG_DATA_HOME/tiny-dictate/models`).
    pub models_dir: Option<PathBuf>,
    /// Localhost WebSocket port for GUI widgets/overlays (`0` disables WebSocket server).
    pub ws_port: u16,
    /// Maximum recent transcriptions kept in daemon history.
    pub history_limit: usize,
    /// Maximum recording duration in seconds before auto-stopping as a safety guard.
    pub max_recording_secs: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguagesConfig {
    /// Active language mode: `"auto"` (simultaneous multi-language via tinylid) or a pinned code.
    pub mode: String,
    /// Languages kept pre-loaded in RAM and monitored in `"auto"` mode.
    pub active: Vec<String>,
    /// Fallback language when an utterance is too short or ambiguous.
    pub default: String,
    /// When ambiguous, prefer the last confidently detected language before falling back to `default`.
    pub sticky_fallback: bool,
    /// Seconds of VAD-detected speech before running early language detection to start live streaming.
    pub early_detect_speech_secs: f32,
    /// Minimum tinylid probability (0.0..1.0) to lock early streaming to a detected language.
    pub early_confidence: f32,
    /// Minimum tinylid probability on the full utterance to override fallback/default.
    pub final_confidence: f32,
    /// Optional custom pack overrides: e.g. `{ en = "en-es-it-pt.tzf" }`.
    pub pack_overrides: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Capture source: `"mic"` | `"mic_and_system"` | `"system"`.
    pub source: String,
    /// PipeWire target node name/serial (None = system default microphone).
    pub target: Option<String>,
    /// Optional PulseAudio/PipeWire monitor device for system audio (None = `@DEFAULT_MONITOR@`).
    pub system_target: Option<String>,
    /// PipeWire capture latency passed to `pw-record` (e.g. `"40ms"`).
    pub latency: String,
    /// Play subtle PipeWire audio chimes on start, stop, and cancel.
    pub chimes_enabled: bool,
    /// Chime playback volume (0.0..1.0).
    pub chimes_volume: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    /// Worker threads for TinyASR/tinylid (0 = auto, capped to 4 for best cache/latency).
    pub threads: usize,
    /// Beam width for full-context second-pass decoding (4 = default, 1 = greedy/fastest).
    pub beam: usize,
    /// Enable TinyASR low-CPU live streaming mode.
    pub low_cpu: bool,
    /// Enable optional `tinypar.tpar` paragraph/line-break formatting if downloaded.
    pub use_tinypar: bool,
    /// Stop recording automatically when TinyASR's end-of-turn head predicts the speaker finished.
    pub auto_stop_on_eou: bool,
    /// End-of-turn probability threshold for auto-stop (0.0..1.0).
    pub eou_threshold: f32,
    /// Custom vocabulary phrases boosted by TinyASR context biasing (names, jargon, projects).
    pub context_phrases: Vec<String>,
    /// Bias score for `context_phrases` (<= 0 uses TinyASR's default 1.5).
    pub context_score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputConfig {
    /// Enabled primary mode: `"paste"`, `"paste_terminal"`, `"clipboard"`, `"command"`, `"none"`.
    pub mode: String,
    /// Paste shortcut injected via `/dev/uinput`: `"ctrl+v"`, `"ctrl+shift+v"`, `"shift+insert"`.
    pub paste_shortcut: String,
    /// Delay in milliseconds between copying to clipboard and triggering the paste shortcut.
    pub paste_delay_ms: u64,
    /// Restore previous clipboard text after pasting (default false keeps dictated text on clipboard).
    pub restore_clipboard: bool,
    /// Milliseconds to wait after paste before restoring the previous clipboard.
    pub restore_delay_ms: u64,
    /// Optional shell command run with transcript on stdin.
    pub hook_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveConfig {
    /// Automatically save every finalized dictation as Markdown for later review / AI cleanup.
    pub enabled: bool,
    /// Directory where Markdown archive files are saved (defaults to `$XDG_DATA_HOME/tiny-dictate/archive`).
    pub dir: Option<PathBuf>,
    /// `"daily"` (`YYYY-MM-DD.md`) or `"per_entry"` (`YYYY-MM-DD_HH-MM-SS_lang.md`).
    pub layout: String,
    /// Minimum character count to archive (0 = archive everything).
    pub min_chars: usize,
    /// Persist recent widget history across daemon restarts (`history.jsonl`).
    pub persist_history: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DiarizationConfig {
    /// Enable voice-based speaker diarization (lazy-loads WeSpeaker ResNet34-LM ONNX; 0 RAM when off).
    pub enabled: bool,
    /// Meeting mode: lifts 120s recording cap, skips auto-paste, saves speaker-labeled Markdown to archive.
    pub meeting_mode: bool,
    /// Maximum duration in seconds for Meeting Mode (`0.0` = unlimited).
    pub meeting_max_secs: f32,
    /// Cosine similarity threshold for matching an existing speaker cluster (0.35..0.75).
    pub similarity_threshold: f32,
    /// Maximum distinct speakers clustered in a single session.
    pub max_speakers: usize,
    /// Label used for the local mic stream in `mic_and_system` mode.
    pub you_label: String,
    /// Optional enrolled voiceprint name for the device owner (used for passive adaptation).
    pub owner_voice: Option<String>,
    /// Opt-in passive adaptation from guaranteed-owner audio (solo PTT / local mic in calls).
    pub auto_adapt_owner: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    /// Prompt template used by "Copy AI Prompt" and "Clean with AI". Supports `{transcript}` and `{lang}`.
    pub prompt_template: String,
    /// Optional local/CLI command reading prompt from stdin and writing cleaned Markdown to stdout
    /// (e.g. `"~/.local/bin/tiny-dictate-cleanup"`).
    pub cleanup_command: Option<String>,
    /// Local multimodal vision model ID served by the local AI router (default: `"Qwen3-VL-8B-Vision"`).
    pub vision_model: String,
    /// Opt-in automatic vision analysis during live recording (disabled by default to avoid
    /// GPU/router contention while recording).
    pub auto_analyze_live: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutsConfig {
    /// Register native Wayland GlobalShortcuts via `org.freedesktop.portal.GlobalShortcuts`
    /// (enables true hold-to-talk key down/up on KDE Plasma 6).
    pub portal_enabled: bool,
    /// Preferred XDG shortcut trigger for Hold-to-Talk (e.g. `"LOGO+ALT+d"`).
    pub ptt_trigger: String,
    /// Optional preferred trigger for Toggle Dictation.
    pub toggle_trigger: String,
    /// Optional preferred trigger for Cycle Language.
    pub cycle_lang_trigger: String,
    /// Opt-in global shortcut to capture a screenshot directly into the active meeting
    /// (disabled by default to avoid conflicting with existing desktop screenshot shortcuts).
    pub capture_attachment_enabled: bool,
    /// Optional preferred XDG trigger for Capture Meeting Attachment (empty = unbound).
    pub capture_attachment_trigger: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineConfig {
    /// Append a trailing space after dictated text.
    pub trailing_space: bool,
    /// Exact case-insensitive word/phrase replacements applied after transcription.
    pub replacements: BTreeMap<String, String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            socket_path: None,
            models_dir: None,
            ws_port: 47153,
            history_limit: 20,
            max_recording_secs: 120.0,
        }
    }
}

impl Default for LanguagesConfig {
    fn default() -> Self {
        Self {
            mode: "auto".to_string(),
            active: vec!["fi".to_string(), "en".to_string()],
            default: "fi".to_string(),
            sticky_fallback: true,
            early_detect_speech_secs: 0.85,
            early_confidence: 0.72,
            final_confidence: 0.58,
            pack_overrides: BTreeMap::new(),
        }
    }
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            source: "mic".to_string(),
            target: None,
            system_target: None,
            latency: "40ms".to_string(),
            chimes_enabled: true,
            chimes_volume: 0.35,
        }
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            threads: 0,
            beam: tinyasr::DEFAULT_BEAM,
            low_cpu: false,
            use_tinypar: false,
            auto_stop_on_eou: false,
            eou_threshold: 0.82,
            context_phrases: Vec::new(),
            context_score: tinyasr::DEFAULT_CONTEXT_SCORE,
        }
    }
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            mode: "paste".to_string(),
            paste_shortcut: "ctrl+v".to_string(),
            paste_delay_ms: 35,
            restore_clipboard: false,
            restore_delay_ms: 250,
            hook_command: None,
        }
    }
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: None,
            layout: "daily".to_string(),
            min_chars: 0,
            persist_history: true,
        }
    }
}

impl Default for DiarizationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            meeting_mode: false,
            meeting_max_secs: 0.0,
            similarity_threshold: 0.48,
            max_speakers: 8,
            you_label: "You".to_string(),
            owner_voice: None,
            auto_adapt_owner: false,
        }
    }
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            prompt_template: crate::ai::DEFAULT_PROMPT_TEMPLATE.to_string(),
            cleanup_command: None,
            vision_model: crate::vision::DEFAULT_VISION_MODEL.to_string(),
            auto_analyze_live: false,
        }
    }
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            portal_enabled: false,
            ptt_trigger: "LOGO+ALT+d".to_string(),
            toggle_trigger: String::new(),
            cycle_lang_trigger: String::new(),
            capture_attachment_enabled: false,
            capture_attachment_trigger: String::new(),
        }
    }
}

impl Config {
    pub fn load(path_override: Option<&Path>) -> Result<Self, String> {
        let path = match path_override {
            Some(p) => p.to_path_buf(),
            None => default_config_path(),
        };
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read config {}: {e}", path.display()))?;
        toml::from_str(&raw)
            .map_err(|e| format!("failed to parse config {}: {e}", path.display()))
    }

    pub fn save(&self, path_override: Option<&Path>) -> Result<PathBuf, String> {
        let path = match path_override {
            Some(p) => p.to_path_buf(),
            None => default_config_path(),
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create config dir {}: {e}", parent.display()))?;
        }
        let serialized = toml::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize config: {e}"))?;
        crate::archive::atomic_write_file(&path, &serialized)?;
        Ok(path)
    }

    pub fn socket_path(&self) -> PathBuf {
        self.general
            .socket_path
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
            .map(expand_tilde)
            .unwrap_or_else(default_socket_path)
    }

    pub fn models_dir(&self) -> PathBuf {
        if let Some(dir) = self
            .general
            .models_dir
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
        {
            return expand_tilde(dir);
        }
        let xdg = default_models_dir();
        if xdg.join(crate::models::VAD_FILE).exists() {
            return xdg;
        }
        if let Ok(cwd) = std::env::current_dir() {
            let local = cwd.join("models");
            if local.join(crate::models::VAD_FILE).exists() {
                return local;
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            for ancestor in exe.ancestors().skip(1).take(4) {
                let candidate = ancestor.join("models");
                if candidate.join(crate::models::VAD_FILE).exists() {
                    return candidate;
                }
            }
        }
        xdg
    }

    pub fn archive_dir(&self) -> PathBuf {
        match &self.archive.dir {
            Some(p) if !p.as_os_str().is_empty() => expand_tilde(p),
            _ => default_data_dir().join("archive"),
        }
    }

    pub fn history_path(&self) -> PathBuf {
        default_data_dir().join("history.jsonl")
    }

    pub fn voices_path(&self) -> PathBuf {
        default_data_dir().join("voices.json")
    }

    pub fn effective_threads(&self) -> usize {
        if self.engine.threads > 0 {
            return self.engine.threads;
        }
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        cores.clamp(1, 4)
    }
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    if let Some(s) = path.to_str()
        && let Some(rest) = s.strip_prefix("~/")
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return PathBuf::from(home).join(rest);
    }
    path.to_path_buf()
}

pub fn default_config_path() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config")
        .join("tiny-dictate")
        .join("config.toml")
}

pub fn default_data_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", ".local/share").join("tiny-dictate")
}

pub fn default_models_dir() -> PathBuf {
    default_data_dir().join("models")
}

pub fn default_socket_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("tiny-dictate.sock");
    }
    PathBuf::from("/tmp").join("tiny-dictate.sock")
}

fn xdg_dir(env_var: &str, fallback_home_sub: &str) -> PathBuf {
    if let Ok(val) = std::env::var(env_var)
        && !val.is_empty()
    {
        return PathBuf::from(val);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(fallback_home_sub)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_toml() {
        let cfg = Config::default();
        let serialized = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(parsed.languages.mode, "auto");
        assert_eq!(parsed.languages.active, vec!["fi", "en"]);
        assert_eq!(parsed.output.mode, "paste");
        assert!(parsed.archive.enabled);
        assert!(parsed.audio.chimes_enabled);
        assert!(!parsed.shortcuts.portal_enabled);
        assert_eq!(parsed.diarization.meeting_max_secs, 0.0);
    }

    #[test]
    fn expands_tilde_in_models_dir_and_socket_path() {
        let mut cfg = Config::default();
        cfg.general.models_dir = Some(PathBuf::from("~/.local/share/tiny-dictate/models"));
        cfg.general.socket_path = Some(PathBuf::from("~/tiny-dictate.sock"));
        let m = cfg.models_dir();
        let s = cfg.socket_path();
        assert!(!m.to_string_lossy().starts_with("~/"), "not expanded: {m:?}");
        assert!(!s.to_string_lossy().starts_with("~/"), "not expanded: {s:?}");
    }
}
