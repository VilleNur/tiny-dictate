//! Live dictation, Meeting Mode streaming, and 5-second voiceprint enrollment loops.

use super::handlers::*;
use super::{DaemonCtx, DaemonMsg, SubscriberHub, now_ms};
use crate::audio::chimes::{self, ChimeKind};
use crate::audio::{AudioBackend, AudioChannel, AudioStream, CaptureSource, rms_level};
use crate::output::clipboard;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tiny_dictate_core::archive::{self, LiveMeetingWriter};
use tiny_dictate_core::attachments::{self, AttachmentStatus, MeetingAttachment};
use tiny_dictate_core::config::Config;
use tiny_dictate_core::engine::router::DecisionSource;
use tiny_dictate_core::engine::{ModelStore, Utterance, join_words};
use tiny_dictate_core::pipeline::TranscriptContext;
use tiny_dictate_core::protocol::{
    Command, DaemonEvent, DictationState, HistoryEntry, Response, VoiceProfileInfo,
};
use tiny_dictate_core::speaker::{
    self, SPEAKER_MODEL_FILE, SpeakerModel, SpeakerTracker, SpeakerTurn, VoiceProfile,
    format_turns_with_attachments,
};

pub(super) enum SessionOutcome {
    Continue,
    Shutdown,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_listening_session(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    audio_backend: &dyn AudioBackend,
    msg_rx: &mpsc::Receiver<DaemonMsg>,
    next_history_id: &mut u64,
    deferred_downloads: &mut Vec<(String, String, Result<(), String>)>,
    deferred_speaker_dl: &mut Option<Result<(), String>>,
    lang_override: Option<&str>,
    auto_stop_override: Option<bool>,
    start_reply: mpsc::Sender<Response>,
) -> SessionOutcome {
    let source = CaptureSource::parse(&ctx.cfg.audio.source).unwrap_or(CaptureSource::Mic);
    let meeting_mode = ctx.cfg.diarization.meeting_mode;
    let eff_auto_stop = if meeting_mode {
        Some(false)
    } else {
        auto_stop_override
    };

    let wants_mic = matches!(source, CaptureSource::Mic | CaptureSource::MicAndSystem);
    let wants_sys = matches!(source, CaptureSource::System | CaptureSource::MicAndSystem);

    let mut mic_utt: Option<Utterance<'_>> = if wants_mic {
        match store.begin_utterance(ctx.router, lang_override, eff_auto_stop) {
            Ok(u) => Some(u),
            Err(error) => {
                let _ = start_reply.send(Response::Error { error });
                return SessionOutcome::Continue;
            }
        }
    } else {
        None
    };

    let mut sys_utt: Option<Utterance<'_>> = if wants_sys {
        match store.begin_utterance(ctx.router, lang_override, eff_auto_stop) {
            Ok(u) => Some(u),
            Err(error) => {
                let _ = start_reply.send(Response::Error { error });
                return SessionOutcome::Continue;
            }
        }
    } else {
        None
    };

    let mut stream: AudioStream = match audio_backend.start(source) {
        Ok(s) => s,
        Err(error) => {
            let _ = start_reply.send(Response::Error { error });
            return SessionOutcome::Continue;
        }
    };

    // Open incremental archive file immediately when in Meeting Mode.
    let mut live_writer: Option<LiveMeetingWriter> = if meeting_mode {
        match LiveMeetingWriter::open(ctx.cfg) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("[daemon] warning: live meeting archive open failed: {e}");
                ctx.hub.broadcast(&DaemonEvent::Error {
                    message: format!("Could not open live meeting file: {e}"),
                });
                None
            }
        }
    } else {
        None
    };

    let use_voice_diarization = ctx.cfg.diarization.enabled && ctx.speaker_model.is_some();
    let multi_speaker_format =
        use_voice_diarization || source == CaptureSource::MicAndSystem || meeting_mode;
    let start_idx = if source == CaptureSource::MicAndSystem {
        2
    } else {
        1
    };
    let mut tracker = SpeakerTracker::with_profiles(
        ctx.cfg.diarization.similarity_threshold,
        ctx.cfg.diarization.max_speakers,
        start_idx,
        ctx.voices,
    );
    let mut turns: Vec<SpeakerTurn> = Vec::new();
    let mut live_attachments: Vec<MeetingAttachment> = Vec::new();
    let mut live_attachments_dir: Option<PathBuf> = live_writer.as_ref().map(|w| w.attachments_dir());
    let max_secs = if meeting_mode {
        ctx.cfg.diarization.meeting_max_secs
    } else {
        ctx.cfg.general.max_recording_secs
    };
    let mut warned_max_secs = false;

    chimes::play_async(
        ctx.cfg.audio.chimes_enabled,
        ctx.cfg.audio.chimes_volume,
        ChimeKind::Start,
    );

    ctx.hub.broadcast(&DaemonEvent::StateChanged {
        state: DictationState::Listening,
        language_mode: ctx.router.mode().to_string(),
    });
    let _ = start_reply.send(Response::Ok {
        message: Some("listening".to_string()),
        state: Some(Box::new(build_status_ctx(DictationState::Listening, ctx, store))),
    });
    eprintln!(
        "[daemon] listening (mode={}, source={}, meeting={}, diarize={}, live_file={})",
        ctx.router.mode(),
        source.as_str(),
        meeting_mode,
        use_voice_diarization,
        live_writer
            .as_ref()
            .map(|w| w.path().display().to_string())
            .unwrap_or_else(|| "none".to_string())
    );

    let mut last_level_sent = Instant::now();
    let mut user_cancelled = false;
    let mut shutdown_now = false;

    loop {
        let mut stop_loop = false;
        while let Ok(msg) = msg_rx.try_recv() {
            match msg {
                DaemonMsg::PackDownloaded { code, pack, result } => {
                    deferred_downloads.push((code, pack, result));
                }
                DaemonMsg::SpeakerModelDownloaded { result } => {
                    *deferred_speaker_dl = Some(result);
                }
                DaemonMsg::AttachmentCaptureError { message } => {
                    ctx.hub.broadcast(&DaemonEvent::Error { message });
                }
                DaemonMsg::AiSummaryFingerprintUpdated {
                    entry_id,
                    fingerprint,
                } => {
                    if let Some(entry) = ctx.history.iter_mut().find(|h| h.id == entry_id) {
                        entry.last_ai_attachments_fingerprint = if fingerprint.is_empty() {
                            None
                        } else {
                            Some(fingerprint)
                        };
                        if ctx.cfg.archive.persist_history {
                            let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
                        }
                        ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
                            history: ctx.history.iter().map(HistoryEntry::sanitized_for_wire).collect(),
                        });
                    }
                }
                DaemonMsg::AttachmentReady {
                    target_entry_id,
                    timestamp_secs,
                    original_filename,
                    title,
                    comment,
                    prepared_bytes,
                    thumbnail_bytes,
                    already_sanitized,
                } => {
                    if let Some(id) = target_entry_id {
                        if let Err(err) = apply_attachment_to_history(
                            ctx,
                            id,
                            timestamp_secs,
                            original_filename.as_deref(),
                            title.as_deref(),
                            comment.as_deref(),
                            &prepared_bytes,
                            thumbnail_bytes.as_deref(),
                            already_sanitized,
                        ) {
                            ctx.hub.broadcast(&DaemonEvent::Error { message: err });
                        }
                    } else {
                        if live_attachments_dir.is_none() {
                            if let Ok(Some(w)) = LiveMeetingWriter::open(ctx.cfg) {
                                live_attachments_dir = Some(w.attachments_dir());
                                live_writer = Some(w);
                            } else {
                                live_attachments_dir = Some(
                                    ctx.cfg
                                        .archive_dir()
                                        .join(format!("live_{}_attachments", now_ms())),
                                );
                            }
                        }
                        if let Some(ref att_dir) = live_attachments_dir {
                            match attachments::store_attachment_bytes(
                                att_dir,
                                &prepared_bytes,
                                already_sanitized,
                                thumbnail_bytes.as_deref(),
                                timestamp_secs,
                                original_filename.as_deref(),
                                title.as_deref(),
                                comment.as_deref(),
                            ) {
                                Ok(att) => {
                                    if let Some(ref mut w) = live_writer
                                        && let Err(e) = w.append_attachment(&att)
                                    {
                                        eprintln!("[daemon] live attachment write error: {e}");
                                        ctx.hub.broadcast(&DaemonEvent::Error {
                                            message: format!("Live meeting attachment write failed: {e}"),
                                        });
                                    }
                                    live_attachments.push(att.clone());
                                    let _ = attachments::save_metadata(att_dir, &live_attachments);
                                    chimes::play_async(
                                        ctx.cfg.audio.chimes_enabled,
                                        ctx.cfg.audio.chimes_volume * 0.7,
                                        ChimeKind::Start,
                                    );
                                    ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
                                        entry_id: None,
                                        attachments_dir: Some(
                                            att_dir.to_string_lossy().into_owned(),
                                        ),
                                        attachments: live_attachments.clone(),
                                    });
                                    if ctx.cfg.ai.auto_analyze_live {
                                        spawn_single_attachment_analysis(
                                            None,
                                            att_dir.clone(),
                                            att,
                                            ctx.cfg.ai.vision_model.clone(),
                                            false,
                                            ctx.msg_tx,
                                        );
                                    }
                                }
                                Err(err) => {
                                    ctx.hub.broadcast(&DaemonEvent::Error { message: err });
                                }
                            }
                        }
                    }
                }
                DaemonMsg::AttachmentAnalyzed {
                    target_entry_id,
                    attachment_id,
                    result,
                } => {
                    if let Some(id) = target_entry_id {
                        apply_attachment_analysis_to_history(ctx, id, &attachment_id, result);
                    } else if let Some(att) =
                        live_attachments.iter_mut().find(|a| a.id == attachment_id)
                    {
                        match result {
                            Ok(analysis) => {
                                att.analysis = Some(analysis);
                                att.status = AttachmentStatus::Analyzed;
                                att.error = None;
                            }
                            Err(err) => {
                                att.status = AttachmentStatus::Failed;
                                att.error = Some(err);
                            }
                        }
                        if let Some(ref att_dir) = live_attachments_dir {
                            let _ = attachments::save_metadata(att_dir, &live_attachments);
                        }
                        ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
                            entry_id: None,
                            attachments_dir: live_attachments_dir
                                .as_ref()
                                .map(|p| p.to_string_lossy().into_owned()),
                            attachments: live_attachments.clone(),
                        });
                    }
                }
                DaemonMsg::Rpc { cmd, reply } => match cmd {
                    Command::Auth { .. } => {
                        let _ = reply.send(Response::Ok {
                            message: Some("authenticated".to_string()),
                            state: None,
                        });
                    }
                    Command::Stop | Command::Toggle { .. } => {
                        let _ = reply.send(Response::Ok {
                            message: Some("finalizing".to_string()),
                            state: Some(Box::new(build_status_ctx(DictationState::Finalizing, ctx, store))),
                        });
                        stop_loop = true;
                        break;
                    }
                    Command::Cancel => {
                        let _ = reply.send(Response::Ok {
                            message: Some("cancelled".to_string()),
                            state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
                        });
                        user_cancelled = true;
                        stop_loop = true;
                        break;
                    }
                    Command::Bookmark { note } => {
                        // Use audio timeline (matches turn timestamps) instead of wall-clock Instant.
                        let ts = mic_utt
                            .as_ref()
                            .map(Utterance::duration_secs)
                            .unwrap_or(0.0)
                            .max(sys_utt.as_ref().map(Utterance::duration_secs).unwrap_or(0.0));
                        let label = note
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Highlight")
                            .to_string();
                        turns.push(SpeakerTurn {
                            speaker: String::new(),
                            lang: String::new(),
                            text: label.clone(),
                            start_secs: ts,
                            is_bookmark: true,
                        });
                        if let Some(ref mut w) = live_writer
                            && let Err(e) = w.append_bookmark(ts, &label)
                        {
                            eprintln!("[daemon] live bookmark write error: {e}");
                            ctx.hub.broadcast(&DaemonEvent::Error {
                                message: format!("Live meeting bookmark write failed: {e}"),
                            });
                        }
                        chimes::play_async(
                            ctx.cfg.audio.chimes_enabled,
                            ctx.cfg.audio.chimes_volume * 0.7,
                            ChimeKind::Start,
                        );
                        ctx.hub.broadcast(&DaemonEvent::BookmarkAdded {
                            timestamp_secs: ts,
                            note: label.clone(),
                        });
                        eprintln!("[daemon] bookmark added at {:.1}s", ts);
                        let _ = reply.send(Response::Ok {
                            message: Some(format!("bookmarked: {label}")),
                            state: None,
                        });
                    }
                    Command::Start { .. } => {
                        let _ = reply.send(Response::Ok {
                            message: Some("already listening".to_string()),
                            state: Some(Box::new(build_status_ctx(DictationState::Listening, ctx, store))),
                        });
                    }
                    Command::Status => {
                        let mut st = build_status_ctx(DictationState::Listening, ctx, store);
                        st.live_attachments = live_attachments.clone();
                        st.live_attachments_dir = live_attachments_dir
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned());
                        let _ = reply.send(Response::Ok {
                            message: None,
                            state: Some(Box::new(st)),
                        });
                    }
                    Command::SetLang { mode } => {
                        let resp = handle_set_lang(ctx, store, &mode, DictationState::Listening);
                        let _ = reply.send(resp);
                    }
                    Command::CycleLang => {
                        let resp = handle_cycle_lang(ctx, store, DictationState::Listening);
                        let _ = reply.send(resp);
                    }
                    Command::Copy { text } => {
                        let resp = match clipboard::write_text(&text, false) {
                            Ok(()) => Response::Ok {
                                message: Some("copied".to_string()),
                                state: None,
                            },
                            Err(error) => Response::Error { error },
                        };
                        let _ = reply.send(resp);
                    }
                    Command::CopyAiPrompt { id } => {
                        let _ = reply.send(handle_copy_ai_prompt(ctx.cfg, id, ctx.history));
                    }
                    Command::CleanWithAi { id } => {
                        let _ = reply.send(handle_clean_with_ai(
                            ctx.cfg,
                            id,
                            ctx.history,
                            ctx.hub,
                            ctx.msg_tx,
                            ctx.ai_cancel_slot,
                        ));
                    }
                    Command::CancelAiCleanup => {
                        let _ = reply.send(handle_cancel_ai_cleanup(ctx.ai_cancel_slot));
                    }
                    Command::SaveAiResult {
                        id,
                        label,
                        text,
                        copy,
                    } => {
                        let _ = reply.send(handle_save_ai_result(
                            ctx.cfg,
                            id,
                            &label,
                            &text,
                            copy,
                            ctx.history,
                            ctx.hub,
                        ));
                    }
                    Command::CaptureScreenshot {
                        entry_id,
                        title,
                        comment,
                    } => {
                        // Record audio timestamp BEFORE launching Spectacle so selection time never shifts it!
                        let ts = mic_utt
                            .as_ref()
                            .map(Utterance::duration_secs)
                            .unwrap_or(0.0)
                            .max(sys_utt.as_ref().map(Utterance::duration_secs).unwrap_or(0.0));
                        spawn_capture_screenshot(entry_id, ts, title, comment, ctx.msg_tx);
                        let _ = reply.send(Response::Ok {
                            message: Some("Select a region in Spectacle…".to_string()),
                            state: None,
                        });
                    }
                    Command::AttachImages {
                        entry_id,
                        paths,
                        title,
                        comment,
                        timestamp_secs,
                    } => {
                        let ts = timestamp_secs.unwrap_or_else(|| {
                            mic_utt
                                .as_ref()
                                .map(Utterance::duration_secs)
                                .unwrap_or(0.0)
                                .max(sys_utt.as_ref().map(Utterance::duration_secs).unwrap_or(0.0))
                        });
                        spawn_attach_images(entry_id, paths, ts, title, comment, ctx.msg_tx);
                        let _ = reply.send(Response::Ok {
                            message: Some("Attaching image(s)…".to_string()),
                            state: None,
                        });
                    }
                    Command::PasteClipboardImage {
                        entry_id,
                        title,
                        comment,
                        timestamp_secs,
                    } => {
                        let ts = timestamp_secs.unwrap_or_else(|| {
                            mic_utt
                                .as_ref()
                                .map(Utterance::duration_secs)
                                .unwrap_or(0.0)
                                .max(sys_utt.as_ref().map(Utterance::duration_secs).unwrap_or(0.0))
                        });
                        spawn_paste_clipboard_image(entry_id, ts, title, comment, ctx.msg_tx);
                        let _ = reply.send(Response::Ok {
                            message: Some("Reading clipboard image…".to_string()),
                            state: None,
                        });
                    }
                    Command::UpdateAttachment {
                        entry_id,
                        attachment_id,
                        patch,
                    } => {
                        let resp = if let Some(id) = entry_id {
                            handle_update_history_attachment(ctx, id, &attachment_id, patch)
                        } else if let Some(att) =
                            live_attachments.iter_mut().find(|a| a.id == attachment_id)
                        {
                            attachments::apply_patch(att, &patch);
                            if let Some(ref att_dir) = live_attachments_dir {
                                let _ = attachments::save_metadata(att_dir, &live_attachments);
                            }
                            ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
                                entry_id: None,
                                attachments_dir: live_attachments_dir
                                    .as_ref()
                                    .map(|p| p.to_string_lossy().into_owned()),
                                attachments: live_attachments.clone(),
                            });
                            Response::Ok {
                                message: Some("attachment updated".to_string()),
                                state: None,
                            }
                        } else {
                            Response::Error {
                                error: format!("live attachment '{attachment_id}' not found"),
                            }
                        };
                        let _ = reply.send(resp);
                    }
                    Command::RemoveAttachment {
                        entry_id,
                        attachment_id,
                    } => {
                        let resp = if let Some(id) = entry_id {
                            handle_remove_history_attachment(ctx, id, &attachment_id)
                        } else if let Some(pos) =
                            live_attachments.iter().position(|a| a.id == attachment_id)
                        {
                            let removed = live_attachments.remove(pos);
                            if let Some(ref att_dir) = live_attachments_dir {
                                attachments::remove_attachment_files(att_dir, &removed);
                                let _ = attachments::save_metadata(att_dir, &live_attachments);
                            }
                            ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
                                entry_id: None,
                                attachments_dir: live_attachments_dir
                                    .as_ref()
                                    .map(|p| p.to_string_lossy().into_owned()),
                                attachments: live_attachments.clone(),
                            });
                            Response::Ok {
                                message: Some("attachment removed".to_string()),
                                state: None,
                            }
                        } else {
                            Response::Error {
                                error: format!("live attachment '{attachment_id}' not found"),
                            }
                        };
                        let _ = reply.send(resp);
                    }
                    Command::AnalyzeAttachment {
                        entry_id,
                        attachment_id,
                        force,
                    } => {
                        let resp = if let Some(id) = entry_id {
                            handle_analyze_history_attachment(ctx, id, &attachment_id, force)
                        } else if let Some(att_dir) = live_attachments_dir.clone()
                            && let Some(att) =
                                live_attachments.iter_mut().find(|a| a.id == attachment_id)
                        {
                            att.status = AttachmentStatus::Analyzing;
                            att.error = None;
                            let att_clone = att.clone();
                            ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
                                entry_id: None,
                                attachments_dir: Some(att_dir.to_string_lossy().into_owned()),
                                attachments: live_attachments.clone(),
                            });
                            spawn_single_attachment_analysis(
                                None,
                                att_dir,
                                att_clone,
                                ctx.cfg.ai.vision_model.clone(),
                                force,
                                ctx.msg_tx,
                            );
                            Response::Ok {
                                message: Some("analyzing attachment locally…".to_string()),
                                state: None,
                            }
                        } else {
                            Response::Error {
                                error: format!("live attachment '{attachment_id}' not found"),
                            }
                        };
                        let _ = reply.send(resp);
                    }
                    Command::ImportMeetingBundle { .. } => {
                        let _ = reply.send(Response::Error {
                            error: "stop recording before importing a meeting bundle".to_string(),
                        });
                    }
                    Command::RenameSpeaker {
                        id,
                        from,
                        to,
                        learn_voice,
                    } => {
                        let resp = handle_rename_speaker(
                            ctx,
                            store,
                            id,
                            &from,
                            &to,
                            learn_voice,
                            DictationState::Listening,
                        );
                        let _ = reply.send(resp);
                    }
                    Command::SetOutput { mode } => {
                        let resp = handle_set_output(ctx, store, &mode, DictationState::Listening);
                        let _ = reply.send(resp);
                    }
                    Command::DeleteHistory { id, delete_cleaned } => {
                        let resp = handle_delete_history(
                            ctx,
                            store,
                            id,
                            delete_cleaned,
                            DictationState::Listening,
                        );
                        let _ = reply.send(resp);
                    }
                    Command::ToggleStar { id } => {
                        let resp = handle_toggle_star(ctx, store, id, DictationState::Listening);
                        let _ = reply.send(resp);
                    }
                    Command::ClearHistory => {
                        let resp = handle_clear_history(ctx, store, DictationState::Listening);
                        let _ = reply.send(resp);
                    }
                    Command::AddLanguage { .. }
                    | Command::RemoveLanguage { .. }
                    | Command::UpdateSettings { .. }
                    | Command::SetVocabulary { .. }
                    | Command::EnrollVoice { .. }
                    | Command::DeleteVoice { .. } => {
                        let _ = reply.send(Response::Error {
                            error: "stop recording before changing settings or voiceprints"
                                .to_string(),
                        });
                    }
                    Command::Shutdown => {
                        let _ = reply.send(Response::Ok {
                            message: Some("shutting down".to_string()),
                            state: None,
                        });
                        shutdown_now = true;
                        stop_loop = true;
                        break;
                    }
                    Command::Subscribe => {
                        let _ = reply.send(Response::Error {
                            error: "subscribe handled by accept loop".to_string(),
                        });
                    }
                },
            }
        }

        if stop_loop {
            break;
        }

        match stream.rx.recv_timeout(Duration::from_millis(25)) {
            Ok(chunk) => {
                if let Some(warn) = chunk.warning {
                    eprintln!("[daemon] audio warning: {warn}");
                    ctx.hub.broadcast(&DaemonEvent::Error { message: warn });
                }
                if chunk.samples.is_empty() {
                    continue;
                }

                if last_level_sent.elapsed() >= Duration::from_millis(75) {
                    ctx.hub.broadcast(&DaemonEvent::AudioLevel {
                        rms: rms_level(&chunk.samples),
                    });
                    last_level_sent = Instant::now();
                }

                let target_utt = match chunk.channel {
                    AudioChannel::Mic => mic_utt.as_mut(),
                    AudioChannel::System => sys_utt.as_mut(),
                };

                if let Some(utt) = target_utt {
                    match utt.push(ctx.router, &chunk.samples) {
                        Ok(step) => {
                            if let Some(dec) = step.lang_detected
                                && let Some(conf) = dec.confidence
                            {
                                ctx.hub.broadcast(&DaemonEvent::LanguageDetected {
                                    lang: dec.lang.clone(),
                                    confidence: conf,
                                    stage: "early".to_string(),
                                });
                            }

                            if multi_speaker_format && !step.newly_committed.is_empty() {
                                let lang = utt
                                    .locked_lang()
                                    .unwrap_or(ctx.router.active_languages()[0].as_str())
                                    .to_string();
                                push_speaker_turn(
                                    chunk.channel,
                                    &step.newly_committed,
                                    utt,
                                    &lang,
                                    source,
                                    ctx.cfg,
                                    ctx.speaker_model.as_ref(),
                                    &mut tracker,
                                    &mut turns,
                                    live_writer.as_mut(),
                                    ctx.hub,
                                );
                                if meeting_mode
                                    && let Some(last_w) = step.newly_committed.last()
                                {
                                    utt.trim_before_secs(last_w.end - 2.0);
                                }
                            }

                            if let Some(p) = step.partial {
                                let committed_display = if multi_speaker_format && !turns.is_empty()
                                {
                                    let last = &turns[turns.len() - 1];
                                    if last.is_bookmark {
                                        format!("★ {}", last.text)
                                    } else {
                                        format!("{}: {}", last.speaker, last.text)
                                    }
                                } else {
                                    p.committed
                                };
                                ctx.hub.broadcast(&DaemonEvent::Partial {
                                    lang: p.lang,
                                    committed: committed_display,
                                    open: p.open,
                                    tail: p.tail,
                                });
                            }

                            let dur = utt.duration_secs();
                            if max_secs > 0.0 && !warned_max_secs && max_secs >= 120.0 && dur >= max_secs - 60.0 {
                                warned_max_secs = true;
                                ctx.hub.broadcast(&DaemonEvent::Error {
                                    message: "Recording will auto-stop in 60 seconds (max duration limit).".to_string(),
                                });
                            }
                            if step.should_auto_stop || (max_secs > 0.0 && dur >= max_secs) {
                                break;
                            }
                        }
                        Err(e) => {
                            // Never discard a live meeting on an ASR error: finalize what exists,
                            // keep the file, record a history entry, and surface the error.
                            eprintln!("[daemon] ASR push error (preserving partial transcript): {e}");
                            ctx.hub.broadcast(&DaemonEvent::Error {
                                message: format!("Transcription error (saving captured transcript): {e}"),
                            });
                            break;
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // Explicit user Cancel discards the live file without adding history or emitting text.
    if user_cancelled {
        stream.stop();
        if let Some(w) = live_writer {
            w.discard();
        }
        chimes::play_async(
            ctx.cfg.audio.chimes_enabled,
            ctx.cfg.audio.chimes_volume,
            ChimeKind::Cancel,
        );
        ctx.hub.broadcast(&DaemonEvent::Cancelled);
        ctx.hub.broadcast(&DaemonEvent::StateChanged {
            state: DictationState::Idle,
            language_mode: ctx.router.mode().to_string(),
        });
        eprintln!("[daemon] cancelled recording");
        return SessionOutcome::Continue;
    }

    // Finalize (covers normal Stop, auto-stop, ASR error recovery, and clean Shutdown).
    stream.stop();
    if !shutdown_now {
        chimes::play_async(
            ctx.cfg.audio.chimes_enabled,
            ctx.cfg.audio.chimes_volume,
            ChimeKind::Stop,
        );
    }
    while let Ok(chunk) = stream.rx.try_recv() {
        if chunk.samples.is_empty() {
            continue;
        }
        let target_utt = match chunk.channel {
            AudioChannel::Mic => mic_utt.as_mut(),
            AudioChannel::System => sys_utt.as_mut(),
        };
        if let Some(utt) = target_utt
            && let Ok(step) = utt.push(ctx.router, &chunk.samples)
            && multi_speaker_format
            && !step.newly_committed.is_empty()
        {
            let lang = utt
                .locked_lang()
                .unwrap_or(ctx.router.active_languages()[0].as_str())
                .to_string();
            push_speaker_turn(
                chunk.channel,
                &step.newly_committed,
                utt,
                &lang,
                source,
                ctx.cfg,
                ctx.speaker_model.as_ref(),
                &mut tracker,
                &mut turns,
                live_writer.as_mut(),
                ctx.hub,
            );
        }
    }

    ctx.hub.broadcast(&DaemonEvent::StateChanged {
        state: DictationState::Finalizing,
        language_mode: ctx.router.mode().to_string(),
    });

    let t_fin = Instant::now();
    let mut final_lang = ctx.router.active_languages()[0].clone();
    let mut final_conf: Option<f32> = None;
    let mut total_dur: f32 = 0.0;
    let mut plain_text = String::new();
    let mut owner_adapt_pcm: Vec<f32> = Vec::new();
    let want_owner_adapt = ctx.cfg.diarization.auto_adapt_owner
        && ctx
            .cfg
            .diarization
            .owner_voice
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        && ctx.speaker_model.is_some()
        && ((source == CaptureSource::Mic && !meeting_mode)
            || source == CaptureSource::MicAndSystem);

    let mut finish_channel = |channel: AudioChannel, utt: Utterance<'_>| {
        let dur = utt.duration_secs();
        total_dur = total_dur.max(dur);
        if want_owner_adapt && channel == AudioChannel::Mic {
            owner_adapt_pcm = utt.pcm_slice(0.0, dur.min(8.0)).to_vec();
        }

        match utt.finish_for_meeting(ctx.router) {
            Ok(fin) => {
                if let Some(ref dec) = fin.decision {
                    let stage = match dec.source {
                        DecisionSource::FinalLid => "final",
                        DecisionSource::Fallback => "fallback",
                        _ => "final",
                    };
                    ctx.hub.broadcast(&DaemonEvent::LanguageDetected {
                        lang: dec.lang.clone(),
                        confidence: dec.confidence.unwrap_or(0.0),
                        stage: stage.to_string(),
                    });
                }
                if !fin.transcript.text.is_empty() {
                    final_lang = fin.transcript.lang.clone();
                    final_conf = fin.transcript.confidence;
                }

                if multi_speaker_format {
                    if !fin.trailing_words.is_empty() {
                        let start = fin.trailing_words.first().map(|w| w.start).unwrap_or(0.0);
                        let end = fin.trailing_words.last().map(|w| w.end).unwrap_or(dur);
                        let seg_pcm = fin.pcm_slice((start - 0.10).max(0.0), end + 0.10);
                        let spk = resolve_speaker_label(
                            channel,
                            seg_pcm,
                            source,
                            ctx.cfg,
                            ctx.speaker_model.as_ref(),
                            &mut tracker,
                        );
                        let text = join_words(&fin.trailing_words);
                        if !text.is_empty() {
                            turns.push(SpeakerTurn {
                                speaker: spk,
                                lang: fin.transcript.lang,
                                text,
                                start_secs: start,
                                is_bookmark: false,
                            });
                        }
                    }
                } else {
                    plain_text = fin.transcript.text;
                }
            }
            Err(e) => {
                eprintln!("[daemon] finalize error ({channel:?}): {e}");
                ctx.hub.broadcast(&DaemonEvent::Error { message: e });
            }
        }
    };

    if let Some(u) = mic_utt {
        finish_channel(AudioChannel::Mic, u);
    }
    if let Some(u) = sys_utt {
        finish_channel(AudioChannel::System, u);
    }

    // Opt-in safe passive adaptation from guaranteed-owner mic audio (solo PTT or local mic in calls).
    if !shutdown_now
        && !ctx.voices_save_blocked
        && want_owner_adapt
        && !owner_adapt_pcm.is_empty()
        && let Some(model) = ctx.speaker_model.as_ref()
        && let Some(ref owner_name) = ctx.cfg.diarization.owner_voice
        && let Ok(true) =
            speaker::maybe_adapt_owner_voice(model, ctx.voices, owner_name, &owner_adapt_pcm)
    {
        if let Err(e) = speaker::save_voices(&ctx.cfg.voices_path(), ctx.voices) {
            eprintln!("[daemon] warning: failed saving adapted owner voiceprint: {e}");
        } else {
            let infos: Vec<VoiceProfileInfo> = ctx.voices.iter().map(VoiceProfile::info).collect();
            ctx.hub
                .broadcast(&DaemonEvent::VoicesChanged { voices: infos });
            ctx.hub.broadcast(&DaemonEvent::SettingsChanged {
                settings: build_settings_ctx(ctx),
            });
            eprintln!("[daemon] adapted owner voiceprint '{owner_name}' from new acoustic environment");
        }
    }

    let decode_ms = t_fin.elapsed().as_millis() as u64;
    let transcript_ctx = TranscriptContext {
        lang: final_lang.clone(),
        confidence: final_conf,
    };

    let processed = if multi_speaker_format || !turns.is_empty() || !live_attachments.is_empty() {
        turns.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
        let formatted = format_turns_with_attachments(&turns, &live_attachments);
        if formatted.is_empty() {
            String::new()
        } else {
            ctx.pipeline.run(formatted, &transcript_ctx)
        }
    } else {
        ctx.pipeline.run(plain_text, &transcript_ctx)
    };

    let id = *next_history_id;
    *next_history_id += 1;
    let timestamp_ms = now_ms();
    let mut archive_file: Option<String> = None;
    let anon_embeddings = tracker.export_anonymous_embeddings();
    let learnable_speakers: Vec<String> = anon_embeddings.keys().cloned().collect();

    if !processed.is_empty() || !live_attachments.is_empty() {
        if let Some(ref att_dir) = live_attachments_dir
            && !live_attachments.is_empty()
        {
            let _ = attachments::save_metadata(att_dir, &live_attachments);
        }
        let mut entry = HistoryEntry {
            id,
            entry_uid: Some(archive::generate_entry_uid()),
            timestamp_ms,
            lang: final_lang.clone(),
            confidence: final_conf,
            text: processed.clone(),
            duration_secs: total_dur,
            decode_ms,
            starred: false,
            archive_file: None,
            speaker_embeddings: anon_embeddings,
            learnable_speakers: learnable_speakers.clone(),
            attachments_dir: live_attachments_dir
                .as_ref()
                .filter(|_| !live_attachments.is_empty())
                .map(|p| p.to_string_lossy().into_owned()),
            attachments: live_attachments,
            last_ai_attachments_fingerprint: None,
        };

        if let Some(w) = live_writer.take() {
            let fallback_path = w.path().to_string_lossy().into_owned();
            match w.finalize_with_text(&processed) {
                Ok(Some(path)) => {
                    let p = path.to_string_lossy().into_owned();
                    entry.archive_file = Some(p.clone());
                    archive_file = Some(p);
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("[daemon] live meeting finalize error: {err}");
                    ctx.hub.broadcast(&DaemonEvent::Error {
                        message: format!("Meeting final save failed (live file preserved): {err}"),
                    });
                    entry.archive_file = Some(fallback_path.clone());
                    archive_file = Some(fallback_path);
                }
            }
        } else {
            match archive::save_entry(ctx.cfg, &entry) {
                Ok(Some(path)) => {
                    let p = path.to_string_lossy().into_owned();
                    entry.archive_file = Some(p.clone());
                    archive_file = Some(p);
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("[daemon] archive error: {err}");
                    ctx.hub.broadcast(&DaemonEvent::Error { message: err });
                }
            }
        }

        if ctx.cfg.general.history_limit > 0 {
            while ctx.history.len() >= ctx.cfg.general.history_limit {
                if let Some(idx) = ctx.history.iter().rposition(|e| !e.starred) {
                    ctx.history.remove(idx);
                } else {
                    ctx.history.pop_back();
                }
            }
            ctx.history.push_front(entry);
            if ctx.cfg.archive.persist_history
                && let Err(e) = archive::save_history(&ctx.cfg.history_path(), ctx.history)
            {
                eprintln!("[daemon] history save error: {e}");
                ctx.hub.broadcast(&DaemonEvent::Error { message: e });
            }
        }

        if !meeting_mode && !shutdown_now {
            let sink_errors = ctx.output.emit(&processed, &transcript_ctx);
            for err in sink_errors {
                eprintln!("[daemon] output error: {err}");
                ctx.hub.broadcast(&DaemonEvent::Error { message: err });
            }
        }

        // Privacy: log only metadata (language, duration, decode latency, char count) — never transcript text.
        eprintln!(
            "[daemon] [{}] ({:.1}s audio, {}ms decode, {} chars{})",
            final_lang,
            total_dur,
            decode_ms,
            processed.chars().count(),
            if meeting_mode { ", meeting" } else { "" },
        );
    } else {
        if let Some(w) = live_writer.take() {
            w.finish();
        }
        eprintln!(
            "[daemon] ({:.1}s audio, {}ms decode): <no speech>",
            total_dur, decode_ms
        );
    }

    if shutdown_now {
        return SessionOutcome::Shutdown;
    }

    ctx.hub.broadcast(&DaemonEvent::Final {
        id,
        timestamp_ms,
        lang: final_lang,
        confidence: final_conf,
        text: processed,
        duration_secs: total_dur,
        decode_ms,
        starred: false,
        archive_file,
        learnable_speakers,
    });

    ctx.hub.broadcast(&DaemonEvent::StateChanged {
        state: DictationState::Idle,
        language_mode: ctx.router.mode().to_string(),
    });
    SessionOutcome::Continue
}

/// Records ~5 seconds of clean speech from Mic, extracts a 256-D WeSpeaker voiceprint,
/// and saves it to `voices.json`.
pub(super) fn handle_enroll_voice(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    audio_backend: &dyn AudioBackend,
    msg_rx: &mpsc::Receiver<DaemonMsg>,
    deferred_downloads: &mut Vec<(String, String, Result<(), String>)>,
    deferred_speaker_dl: &mut Option<Result<(), String>>,
    raw_name: &str,
) -> Response {
    let name = raw_name.trim();
    if name.is_empty() {
        return Response::Error {
            error: "voiceprint name cannot be empty".to_string(),
        };
    }
    if ctx.voices_save_blocked {
        return Response::Error {
            error: "voices.json is blocked due to an earlier read/quarantine error; resolve it before enrolling".to_string(),
        };
    }

    // Ensure WeSpeaker model is loaded (load temporarily if on disk and not yet loaded).
    if ctx.speaker_model.is_none() {
        let model_path = ctx.cfg.models_dir().join(SPEAKER_MODEL_FILE);
        if !model_path.exists() {
            return Response::Error {
                error: "enable Voice Speaker Diarization first to download WeSpeaker model"
                    .to_string(),
            };
        }
        match SpeakerModel::load(&model_path) {
            Ok(m) => *ctx.speaker_model = Some(m),
            Err(error) => return Response::Error { error },
        }
    }

    let mut stream = match audio_backend.start(CaptureSource::Mic) {
        Ok(s) => s,
        Err(error) => return Response::Error { error },
    };

    chimes::play_async(
        ctx.cfg.audio.chimes_enabled,
        ctx.cfg.audio.chimes_volume,
        ChimeKind::Start,
    );
    ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
        active: true,
        name: Some(name.to_string()),
        progress_secs: 0.0,
        done: false,
        error: None,
    });

    const TARGET_SECS: f32 = 5.0;
    const NO_AUDIO_TIMEOUT: Duration = Duration::from_secs(5);
    const MAX_ENROLL_WALL: Duration = Duration::from_secs(12);
    let target_samples = (tinyasr::SAMPLE_RATE as f32 * TARGET_SECS) as usize;
    let mut pcm = Vec::with_capacity(target_samples);
    let started = Instant::now();
    let mut last_audio = Instant::now();
    let mut last_progress = Instant::now();
    let mut cancelled = false;
    let mut stop_early = false;
    let mut timed_out = false;

    while pcm.len() < target_samples {
        while let Ok(msg) = msg_rx.try_recv() {
            match msg {
                DaemonMsg::PackDownloaded { code, pack, result } => {
                    deferred_downloads.push((code, pack, result));
                }
                DaemonMsg::SpeakerModelDownloaded { result } => {
                    *deferred_speaker_dl = Some(result);
                }
                DaemonMsg::AttachmentCaptureError { message } => {
                    ctx.hub.broadcast(&DaemonEvent::Error { message });
                }
                DaemonMsg::AttachmentReady { .. }
                | DaemonMsg::AttachmentAnalyzed { .. }
                | DaemonMsg::AiSummaryFingerprintUpdated { .. } => {}
                DaemonMsg::Rpc { cmd, reply } => match cmd {
                    Command::Cancel => {
                        cancelled = true;
                        let _ = reply.send(Response::Ok {
                            message: Some("enrollment cancelled".to_string()),
                            state: None,
                        });
                    }
                    Command::Stop => {
                        stop_early = true;
                        let _ = reply.send(Response::Ok {
                            message: Some("finishing enrollment".to_string()),
                            state: None,
                        });
                    }
                    _ => {
                        let _ = reply.send(Response::Error {
                            error: "voice enrollment in progress (speak for 5s or cancel)"
                                .to_string(),
                        });
                    }
                },
            }
        }
        if cancelled || stop_early {
            break;
        }
        if started.elapsed() >= MAX_ENROLL_WALL || last_audio.elapsed() >= NO_AUDIO_TIMEOUT {
            timed_out = true;
            break;
        }
        match stream.rx.recv_timeout(Duration::from_millis(25)) {
            Ok(chunk) => {
                if chunk.samples.is_empty() {
                    continue;
                }
                last_audio = Instant::now();
                pcm.extend_from_slice(&chunk.samples);
                if last_progress.elapsed() >= Duration::from_millis(120) {
                    ctx.hub.broadcast(&DaemonEvent::AudioLevel {
                        rms: rms_level(&chunk.samples),
                    });
                    ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
                        active: true,
                        name: Some(name.to_string()),
                        progress_secs: pcm.len() as f32 / tinyasr::SAMPLE_RATE as f32,
                        done: false,
                        error: None,
                    });
                    last_progress = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    stream.stop();

    if cancelled {
        chimes::play_async(
            ctx.cfg.audio.chimes_enabled,
            ctx.cfg.audio.chimes_volume,
            ChimeKind::Cancel,
        );
        ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
            active: false,
            name: Some(name.to_string()),
            progress_secs: 0.0,
            done: true,
            error: Some("cancelled".to_string()),
        });
        return Response::Ok {
            message: Some("enrollment cancelled".to_string()),
            state: None,
        };
    }

    if timed_out && pcm.len() < tinyasr::SAMPLE_RATE as usize {
        let err = "voice enrollment timed out: no audio received from microphone".to_string();
        ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
            active: false,
            name: Some(name.to_string()),
            progress_secs: 0.0,
            done: true,
            error: Some(err.clone()),
        });
        return Response::Error { error: err };
    }

    chimes::play_async(
        ctx.cfg.audio.chimes_enabled,
        ctx.cfg.audio.chimes_volume,
        ChimeKind::Stop,
    );

    // Strip silence via Silero VAD (from tinylid if loaded) so the voiceprint captures pure voice.
    let speech_only = store
        .lid()
        .and_then(|l| l.speech(&pcm))
        .filter(|s| s.len() >= tinyasr::SAMPLE_RATE as usize)
        .unwrap_or(pcm);

    let model = ctx.speaker_model.as_ref().unwrap();
    match model.embed(&speech_only) {
        Ok(emb) => {
            speaker::upsert_voice(ctx.voices, name, emb);
            if let Err(err) = speaker::save_voices(&ctx.cfg.voices_path(), ctx.voices) {
                ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
                    active: false,
                    name: Some(name.to_string()),
                    progress_secs: TARGET_SECS,
                    done: true,
                    error: Some(err.clone()),
                });
                return Response::Error { error: err };
            }
            // Drop temporary model if diarization is currently disabled so idle RAM stays minimal.
            if !ctx.cfg.diarization.enabled {
                *ctx.speaker_model = None;
            }
            let infos: Vec<VoiceProfileInfo> = ctx.voices.iter().map(VoiceProfile::info).collect();
            ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
                active: false,
                name: Some(name.to_string()),
                progress_secs: TARGET_SECS,
                done: true,
                error: None,
            });
            ctx.hub
                .broadcast(&DaemonEvent::VoicesChanged { voices: infos });
            ctx.hub.broadcast(&DaemonEvent::SettingsChanged {
                settings: build_settings_ctx(ctx),
            });
            eprintln!("[daemon] enrolled voiceprint '{name}'");
            Response::Ok {
                message: Some(format!("enrolled voiceprint '{name}'")),
                state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
            }
        }
        Err(err) => {
            ctx.hub.broadcast(&DaemonEvent::VoiceEnrollStatus {
                active: false,
                name: Some(name.to_string()),
                progress_secs: 0.0,
                done: true,
                error: Some(err.clone()),
            });
            Response::Error { error: err }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_speaker_turn(
    channel: AudioChannel,
    words: &[tinyasr::Word],
    utt: &Utterance<'_>,
    lang: &str,
    source: CaptureSource,
    cfg: &Config,
    speaker_model: Option<&SpeakerModel>,
    tracker: &mut SpeakerTracker,
    turns: &mut Vec<SpeakerTurn>,
    live_writer: Option<&mut LiveMeetingWriter>,
    hub: &SubscriberHub,
) {
    let text = join_words(words);
    if text.is_empty() {
        return;
    }
    let start = words.first().map(|w| w.start).unwrap_or(0.0);
    let end = words.last().map(|w| w.end).unwrap_or(start);
    let seg_pcm = utt.pcm_slice((start - 0.10).max(0.0), end + 0.10);
    let speaker = resolve_speaker_label(channel, seg_pcm, source, cfg, speaker_model, tracker);
    if let Some(w) = live_writer
        && let Err(e) = w.append_turn(&speaker, &text)
    {
        eprintln!("[daemon] live meeting write error: {e}");
        hub.broadcast(&DaemonEvent::Error {
            message: format!("Live meeting write failed: {e}"),
        });
    }
    turns.push(SpeakerTurn {
        speaker,
        lang: lang.to_string(),
        text,
        start_secs: start,
        is_bookmark: false,
    });
}

fn resolve_speaker_label(
    channel: AudioChannel,
    seg_pcm: &[f32],
    source: CaptureSource,
    cfg: &Config,
    speaker_model: Option<&SpeakerModel>,
    tracker: &mut SpeakerTracker,
) -> String {
    if source == CaptureSource::MicAndSystem && channel == AudioChannel::Mic {
        return cfg.diarization.you_label.clone();
    }
    if cfg.diarization.enabled
        && let Some(model) = speaker_model
    {
        return tracker.identify(model, seg_pcm);
    }
    if source == CaptureSource::MicAndSystem {
        "Remote".to_string()
    } else {
        "Speaker 1".to_string()
    }
}
