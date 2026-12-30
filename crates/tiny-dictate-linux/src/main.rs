mod attachments_io;
mod audio;
mod client;
mod daemon;
mod output;
mod shortcuts;
mod ws;

use clap::{Parser, Subcommand};
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use tiny_dictate_core::config::{Config, default_config_path};
use tiny_dictate_core::engine::router::LanguageRouter;
use tiny_dictate_core::engine::{self, ModelStore};
use tiny_dictate_core::models;
use tiny_dictate_core::pipeline::{Pipeline, TranscriptContext};
use tiny_dictate_core::protocol::{Command, Response};
use tiny_dictate_core::speaker;

const EXAMPLE_CONFIG: &str = include_str!("../../../config.example.toml");

#[derive(Parser)]
#[command(
    name = "tiny-dictate",
    version,
    about = "Lightweight, expandable push-to-talk & meeting dictation daemon powered by TinyASR"
)]
struct Cli {
    /// Path to config.toml (defaults to ~/.config/tiny-dictate/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    cmd: SubCmd,
}

#[derive(Subcommand)]
enum SubCmd {
    /// Run the resident dictation daemon (keeps models warm in RAM, listens on Unix socket & WebSocket)
    Daemon,
    /// Start listening (bind to press event for hold-to-talk, or use `toggle`)
    Start {
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        auto_stop: bool,
    },
    /// Stop listening, finalize transcript, and emit/save
    Stop,
    /// Toggle listening on/off (ideal for a single KDE Plasma global shortcut)
    Toggle {
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        auto_stop: bool,
    },
    /// Cancel active listening without emitting text
    Cancel,
    /// Insert a live timestamped bookmark into the active recording (`mark "Action item"`)
    Mark {
        note: Option<String>,
    },
    /// View, set, cycle, add, or remove languages ("auto", "fi", "en", "cycle", "add sv", "remove sv")
    Lang {
        mode: Option<String>,
        code: Option<String>,
    },
    /// Switch output preset live ("paste", "paste_terminal", "clipboard", "none")
    Output { mode: String },
    /// Copy text to the Wayland/Klipper clipboard via the running daemon
    Copy { text: String },
    /// Manage boosted vocabulary words (`vocab list`, `vocab add "Melvor Idle"`, `vocab remove "Melvor Idle"`)
    Vocab {
        action: String,
        phrase: Option<String>,
    },
    /// Manage named voiceprints (`voice list`, `voice enroll "Alice"`, `voice delete "Alice"`)
    Voice {
        action: String,
        name: Option<String>,
    },
    /// Rename a speaker in a history entry & its saved Markdown (`rename 5 "Speaker 2" "Matti" --learn`)
    Rename {
        id: u64,
        from: String,
        to: String,
        /// Also absorb this speaker's voice embedding into the target voiceprint
        #[arg(long)]
        learn: bool,
    },
    /// Copy a history entry wrapped in the AI cleanup prompt to clipboard (`ai-prompt 5`)
    AiPrompt { id: u64 },
    /// Run the configured `ai.cleanup_command` on a history entry (`ai-clean 5`)
    AiClean { id: u64 },
    /// Capture a region screenshot via KDE Spectacle and attach it to the active (or specified) meeting
    Capture {
        #[arg(long)]
        entry: Option<u64>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        comment: Option<String>,
    },
    /// Attach one or more image files (PNG/JPEG/WebP) to the active (or specified) meeting (omit files to open picker)
    Attach {
        files: Vec<PathBuf>,
        #[arg(long)]
        entry: Option<u64>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        comment: Option<String>,
    },
    /// Paste an image from the Wayland clipboard as a meeting attachment
    PasteImage {
        #[arg(long)]
        entry: Option<u64>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        comment: Option<String>,
    },
    /// Import a portable meeting bundle (`.zip` or folder exported from Android) into the desktop archive
    ImportBundle {
        bundle: PathBuf,
    },
    /// Query daemon status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Stream live NDJSON events from the daemon (for Plasma widgets, overlays, scripts)
    Subscribe,
    /// Gracefully shut down the daemon
    Shutdown,
    /// Download and inspect TinyASR models
    Models {
        #[command(subcommand)]
        action: ModelsCmd,
    },
    /// Offline one-shot transcription of a WAV file (supports dual-language LID & `--diarize`)
    Transcribe {
        file: PathBuf,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        diarize: bool,
        #[arg(long)]
        json: bool,
    },
    /// Write a commented default config to ~/.config/tiny-dictate/config.toml
    InitConfig {
        #[arg(long)]
        force: bool,
    },
    /// Internal helper: emit the exact production vision chat payload built from `vision.rs`
    #[command(hide = true)]
    VisionRequest {
        #[arg(long)]
        image: Option<PathBuf>,
        #[arg(long)]
        mime: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        comment: Option<String>,
        #[arg(long)]
        model: Option<String>,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    Download {
        #[arg(long, value_delimiter = ',')]
        langs: Option<Vec<String>>,
        #[arg(long)]
        tinypar: bool,
        #[arg(long)]
        force: bool,
    },
    List,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let cfg = Config::load(cli.config.as_deref())?;
    let socket = cfg.socket_path();

    match cli.cmd {
        SubCmd::Daemon => daemon::run(cfg, cli.config),
        SubCmd::Start { lang, auto_stop } => {
            let resp = client::send_command(
                &socket,
                &Command::Start {
                    lang,
                    auto_stop: auto_stop.then_some(true),
                },
            )?;
            print_response(resp, false)
        }
        SubCmd::Stop => print_response(client::send_command(&socket, &Command::Stop)?, false),
        SubCmd::Toggle { lang, auto_stop } => {
            let resp = client::send_command(
                &socket,
                &Command::Toggle {
                    lang,
                    auto_stop: auto_stop.then_some(true),
                },
            )?;
            print_response(resp, false)
        }
        SubCmd::Cancel => print_response(client::send_command(&socket, &Command::Cancel)?, false),
        SubCmd::Mark { note } => {
            let resp = client::send_command(&socket, &Command::Bookmark { note })?;
            print_response(resp, false)
        }
        SubCmd::Lang { mode, code } => {
            let resp = match (mode.as_deref(), code.as_deref()) {
                (None, _) => client::send_command(&socket, &Command::Status)?,
                (Some("cycle"), _) => client::send_command(&socket, &Command::CycleLang)?,
                (Some("add"), Some(c)) => client::send_command(
                    &socket,
                    &Command::AddLanguage {
                        code: c.to_string(),
                    },
                )?,
                (Some("remove") | Some("rm"), Some(c)) => client::send_command(
                    &socket,
                    &Command::RemoveLanguage {
                        code: c.to_string(),
                    },
                )?,
                (Some("add") | Some("remove") | Some("rm"), None) => {
                    return Err("specify a language code, e.g. `tiny-dictate lang add sv`".into());
                }
                (Some(m), _) => client::send_command(
                    &socket,
                    &Command::SetLang {
                        mode: m.to_string(),
                    },
                )?,
            };
            match resp {
                Response::Ok {
                    message,
                    state: Some(st),
                } => {
                    if let Some(m) = message {
                        println!("{m}");
                    }
                    println!(
                        "mode: {} (active: {})",
                        st.language_mode,
                        st.active_languages.join(", ")
                    );
                    Ok(())
                }
                other => print_response(other, false),
            }
        }
        SubCmd::Output { mode } => {
            print_response(client::send_command(&socket, &Command::SetOutput { mode })?, false)
        }
        SubCmd::Copy { text } => {
            print_response(client::send_command(&socket, &Command::Copy { text })?, false)
        }
        SubCmd::Vocab { action, phrase } => {
            let status_resp = client::send_command(&socket, &Command::Status)?;
            let mut phrases = match status_resp {
                Response::Ok { state: Some(st), .. } => st.settings.context_phrases,
                Response::Error { error } => return Err(error),
                _ => Vec::new(),
            };
            match action.as_str() {
                "list" => {
                    if phrases.is_empty() {
                        println!("(no boosted vocabulary phrases)");
                    } else {
                        for p in phrases {
                            println!("  {p}");
                        }
                    }
                    Ok(())
                }
                "add" => {
                    let Some(p) = phrase else {
                        return Err("specify a phrase, e.g. `tiny-dictate vocab add \"Melvor Idle\"`".into());
                    };
                    phrases.push(p);
                    print_response(
                        client::send_command(&socket, &Command::SetVocabulary { phrases })?,
                        false,
                    )
                }
                "remove" | "rm" => {
                    let Some(p) = phrase else {
                        return Err("specify a phrase to remove".into());
                    };
                    phrases.retain(|x| !x.eq_ignore_ascii_case(&p));
                    print_response(
                        client::send_command(&socket, &Command::SetVocabulary { phrases })?,
                        false,
                    )
                }
                other => Err(format!("unknown vocab action '{other}' (expected: list, add, remove)")),
            }
        }
        SubCmd::Voice { action, name } => match action.as_str() {
            "list" => {
                let resp = client::send_command(&socket, &Command::Status)?;
                match resp {
                    Response::Ok { state: Some(st), .. } => {
                        if st.settings.enrolled_voices.is_empty() {
                            println!("(no enrolled voiceprints)");
                        } else {
                            for v in st.settings.enrolled_voices {
                                println!(
                                    "  {} ({} samples, {} prototypes)",
                                    v.name, v.samples_count, v.prototypes_count
                                );
                            }
                        }
                        Ok(())
                    }
                    other => print_response(other, false),
                }
            }
            "enroll" => {
                let Some(n) = name else {
                    return Err("specify a speaker name, e.g. `tiny-dictate voice enroll Alice`".into());
                };
                eprintln!("Speak naturally for 5 seconds to enroll '{n}'...");
                print_response(
                    client::send_command(&socket, &Command::EnrollVoice { name: n })?,
                    false,
                )
            }
            "delete" | "rm" => {
                let Some(n) = name else {
                    return Err("specify a voiceprint name to delete".into());
                };
                print_response(
                    client::send_command(&socket, &Command::DeleteVoice { name: n })?,
                    false,
                )
            }
            other => Err(format!("unknown voice action '{other}' (expected: list, enroll, delete)")),
        },
        SubCmd::Rename {
            id,
            from,
            to,
            learn,
        } => print_response(
            client::send_command(
                &socket,
                &Command::RenameSpeaker {
                    id,
                    from,
                    to,
                    learn_voice: learn,
                },
            )?,
            false,
        ),
        SubCmd::AiPrompt { id } => {
            print_response(client::send_command(&socket, &Command::CopyAiPrompt { id })?, false)
        }
        SubCmd::AiClean { id } => {
            print_response(client::send_command(&socket, &Command::CleanWithAi { id })?, false)
        }
        SubCmd::Capture {
            entry,
            title,
            comment,
        } => print_response(
            client::send_command(
                &socket,
                &Command::CaptureScreenshot {
                    entry_id: entry,
                    title,
                    comment,
                },
            )?,
            false,
        ),
        SubCmd::Attach {
            files,
            entry,
            title,
            comment,
        } => {
            let paths = files
                .into_iter()
                .map(|p| {
                    fs::canonicalize(&p)
                        .unwrap_or(p)
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            print_response(
                client::send_command(
                    &socket,
                    &Command::AttachImages {
                        entry_id: entry,
                        paths,
                        title,
                        comment,
                        timestamp_secs: None,
                    },
                )?,
                false,
            )
        }
        SubCmd::PasteImage {
            entry,
            title,
            comment,
        } => print_response(
            client::send_command(
                &socket,
                &Command::PasteClipboardImage {
                    entry_id: entry,
                    title,
                    comment,
                    timestamp_secs: None,
                },
            )?,
            false,
        ),
        SubCmd::ImportBundle { bundle } => {
            let abs = fs::canonicalize(&bundle)
                .unwrap_or(bundle)
                .to_string_lossy()
                .into_owned();
            print_response(
                client::send_command(
                    &socket,
                    &Command::ImportMeetingBundle { bundle_path: abs },
                )?,
                false,
            )
        }
        SubCmd::Status { json } => {
            print_response(client::send_command(&socket, &Command::Status)?, json)
        }
        SubCmd::Subscribe => client::subscribe(&socket),
        SubCmd::Shutdown => {
            print_response(client::send_command(&socket, &Command::Shutdown)?, false)
        }
        SubCmd::Models { action } => match action {
            ModelsCmd::Download {
                langs,
                tinypar,
                force,
            } => {
                let target_langs = langs.unwrap_or_else(|| cfg.languages.active.clone());
                let include_lid = target_langs.len() > 1 || cfg.languages.mode == "auto";
                let include_para = tinypar || cfg.engine.use_tinypar;
                models::download_models(
                    &cfg.models_dir(),
                    &target_langs,
                    &cfg.languages.pack_overrides,
                    include_lid,
                    include_para,
                    force,
                )?;
                println!("Models ready in {}", cfg.models_dir().display());
                Ok(())
            }
            ModelsCmd::List => {
                let dir = cfg.models_dir();
                let files = models::list_local_models(&dir)?;
                println!("Models directory: {}", dir.display());
                if files.is_empty() {
                    println!("  (empty — run `tiny-dictate models download`)");
                } else {
                    for (name, bytes) in files {
                        println!("  {:<28} {:>6.1} MiB", name, bytes as f64 / (1024.0 * 1024.0));
                    }
                }
                Ok(())
            }
        },
        SubCmd::Transcribe {
            file,
            lang,
            diarize,
            json,
        } => {
            let pcm = audio::read_wav_16k_mono(&file)?;
            let store = ModelStore::load(&cfg)?;
            let mut router = LanguageRouter::new(&cfg.languages, store.loaded_languages());
            let pipeline = Pipeline::from_config(&cfg.pipeline);
            let mut res = if diarize {
                let model_path = cfg.models_dir().join(speaker::SPEAKER_MODEL_FILE);
                let spk_model = speaker::SpeakerModel::load(&model_path)?;
                let voices = speaker::load_voices(&cfg.voices_path());
                let mut tracker = speaker::SpeakerTracker::with_profiles(
                    cfg.diarization.similarity_threshold,
                    cfg.diarization.max_speakers,
                    1,
                    &voices,
                );
                let t0 = std::time::Instant::now();
                let effective = router.effective_mode(lang.as_deref())?.to_string();
                let decision = router.resolve_final(&effective, store.lid(), &pcm);
                let mut utt = store.begin_utterance(&router, Some(&decision.lang), Some(false))?;
                let mut turns = Vec::new();
                for chunk in pcm.chunks(640) {
                    let step = utt.push(&router, chunk)?;
                    if !step.newly_committed.is_empty() {
                        let start = step.newly_committed.first().map(|w| w.start).unwrap_or(0.0);
                        let end = step.newly_committed.last().map(|w| w.end).unwrap_or(start);
                        let spk = tracker.identify(
                            &spk_model,
                            utt.pcm_slice((start - 0.10).max(0.0), end + 0.10),
                        );
                        let text = engine::join_words(&step.newly_committed);
                        if !text.is_empty() {
                            turns.push(speaker::SpeakerTurn {
                                speaker: spk,
                                lang: decision.lang.clone(),
                                text,
                                start_secs: start,
                                is_bookmark: false,
                            });
                        }
                    }
                }
                let fin = utt.finish_for_meeting(&mut router)?;
                if !fin.trailing_words.is_empty() {
                    let start = fin.trailing_words.first().map(|w| w.start).unwrap_or(0.0);
                    let end = fin.trailing_words.last().map(|w| w.end).unwrap_or(start);
                    let seg_pcm = fin.pcm_slice((start - 0.10).max(0.0), end + 0.10);
                    let spk = tracker.identify(&spk_model, seg_pcm);
                    let text = engine::join_words(&fin.trailing_words);
                    if !text.is_empty() {
                        turns.push(speaker::SpeakerTurn {
                            speaker: spk,
                            lang: decision.lang.clone(),
                            text,
                            start_secs: start,
                            is_bookmark: false,
                        });
                    }
                }
                engine::FinalTranscript {
                    lang: decision.lang,
                    confidence: decision.confidence,
                    text: speaker::format_turns(&turns),
                    duration_secs: pcm.len() as f32 / tinyasr::SAMPLE_RATE as f32,
                    decode_ms: t0.elapsed().as_millis() as u64,
                }
            } else {
                store.transcribe_pcm(&mut router, &pcm, lang.as_deref())?
            };
            let ctx = TranscriptContext {
                lang: res.lang.clone(),
                confidence: res.confidence,
            };
            res.text = pipeline.run(res.text, &ctx);

            if json {
                let obj = serde_json::json!({
                    "lang": res.lang,
                    "confidence": res.confidence,
                    "duration_secs": res.duration_secs,
                    "decode_ms": res.decode_ms,
                    "rtf": if res.duration_secs > 0.0 { (res.decode_ms as f32 / 1000.0) / res.duration_secs } else { 0.0 },
                    "text": res.text,
                });
                println!("{}", serde_json::to_string_pretty(&obj).unwrap());
            } else {
                eprintln!(
                    "[transcribe] lang={} conf={} audio={:.2}s decode={}ms",
                    res.lang,
                    res.confidence
                        .map(|c| format!("{c:.2}"))
                        .unwrap_or_else(|| "pinned".to_string()),
                    res.duration_secs,
                    res.decode_ms
                );
                println!("{}", res.text);
            }
            Ok(())
        }
        SubCmd::InitConfig { force } => {
            let dest = cli.config.unwrap_or_else(default_config_path);
            if dest.exists() && !force {
                return Err(format!(
                    "config already exists at {} (use --force to overwrite)",
                    dest.display()
                ));
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
            fs::write(&dest, EXAMPLE_CONFIG)
                .map_err(|e| format!("failed to write {}: {e}", dest.display()))?;
            println!("Wrote default config to {}", dest.display());
            Ok(())
        }
        SubCmd::VisionRequest {
            image,
            mime,
            title,
            comment,
            model,
        } => {
            use tiny_dictate_core::attachments::{AttachmentStatus, MeetingAttachment};
            use tiny_dictate_core::vision::{
                DEFAULT_VISION_MODEL, VISION_MAX_TOKENS, VISION_PROMPT_VERSION,
                build_vision_chat_payload, vision_system_prompt, vision_user_prompt,
            };
            let att = MeetingAttachment {
                id: "bench-att".to_string(),
                timestamp_secs: 0.0,
                filename: "attachment.jpg".to_string(),
                thumbnail_filename: None,
                relative_path: "attachments/attachment.jpg".to_string(),
                original_filename: None,
                mime_type: mime.clone().unwrap_or_else(|| "image/jpeg".to_string()),
                width: 0,
                height: 0,
                size_bytes: 0,
                sha256: String::new(),
                title: title.unwrap_or_default(),
                comment: comment.unwrap_or_default(),
                include_in_ai: true,
                status: AttachmentStatus::Pending,
                error: None,
                analysis: None,
                created_at_ms: 0,
            };
            let target_model = model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_VISION_MODEL);
            let out = if let Some(img_path) = image {
                let bytes = fs::read(&img_path)
                    .map_err(|e| format!("failed to read {}: {e}", img_path.display()))?;
                let mt = mime.as_deref().unwrap_or("image/jpeg");
                build_vision_chat_payload(&bytes, mt, &att, target_model)
            } else {
                serde_json::json!({
                    "prompt_version": VISION_PROMPT_VERSION,
                    "max_tokens": VISION_MAX_TOKENS,
                    "model": target_model,
                    "system": vision_system_prompt(),
                    "user": vision_user_prompt(&att),
                })
            };
            println!("{}", serde_json::to_string(&out).unwrap());
            Ok(())
        }
    }
}

fn print_response(resp: Response, as_json: bool) -> Result<(), String> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(&resp).unwrap());
        return match resp {
            Response::Ok { .. } => Ok(()),
            Response::Error { error } => Err(error),
        };
    }

    match resp {
        Response::Ok { message, state } => {
            if let Some(msg) = message {
                println!("{msg}");
            } else if let Some(st) = state {
                println!("state:      {:?}", st.state);
                println!("lang mode:  {}", st.language_mode);
                println!("active:     {}", st.active_languages.join(", "));
                println!(
                    "last lang:  {}",
                    st.last_detected_lang.as_deref().unwrap_or("-")
                );
                println!("tinylid:    {}", if st.lid_enabled { "enabled" } else { "disabled" });
                println!("output:     {}", st.output_mode);
                println!("source:     {}", st.settings.audio_source);
                println!("meeting:    {}", st.settings.meeting_mode);
                println!("voices:     {}", st.settings.enrolled_voices.len());
            }
            Ok(())
        }
        Response::Error { error } => Err(error),
    }
}
