//! Daemon RPC command handlers, model download finishers, and status/settings builders.

use super::{DaemonCtx, DaemonMsg, SubscriberHub, now_ms, spawn_portal};
use crate::attachments_io;
use crate::audio::CaptureSource;
use crate::output::OutputDispatcher;
use crate::output::clipboard;
use crate::shortcuts::PortalShortcuts;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use tiny_dictate_core::ai::{self, AiCleanupVariant};
use tiny_dictate_core::archive;
use tiny_dictate_core::attachments::{
    self, AttachmentPatch, AttachmentStatus, MeetingAttachment, VisualAnalysis,
};
use tiny_dictate_core::config::Config;
use tiny_dictate_core::engine::ModelStore;
use tiny_dictate_core::engine::router::LanguageRouter;
use tiny_dictate_core::models::{
    LANG_CATALOG, LID_FILE, download_file_with_progress, download_raw_url_with_progress,
    pack_for_lang,
};
use tiny_dictate_core::pipeline::Pipeline;
use tiny_dictate_core::protocol::{
    CatalogEntry, DaemonEvent, DaemonSettings, DaemonStatus, DictationState, HistoryEntry,
    PROTOCOL_VERSION, Response, SettingsPatch, VoiceProfileInfo,
};
use tiny_dictate_core::speaker::{
    self, SPEAKER_MODEL_FILE, SPEAKER_MODEL_URL, SpeakerModel, VoiceProfile,
    rename_speaker_in_text,
};
use tiny_dictate_core::vision;

fn wire_history(history: &VecDeque<HistoryEntry>) -> Vec<HistoryEntry> {
    history.iter().map(HistoryEntry::sanitized_for_wire).collect()
}

pub(super) fn handle_delete_voice(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    name: &str,
) -> Response {
    if ctx.voices_save_blocked {
        return Response::Error {
            error: "voices.json is blocked due to an earlier read/quarantine error; fix it before modifying voiceprints".to_string(),
        };
    }
    let before = ctx.voices.len();
    ctx.voices.retain(|v| !v.name.eq_ignore_ascii_case(name.trim()));
    if ctx.voices.len() == before {
        return Response::Error {
            error: format!("voiceprint '{}' not found", name.trim()),
        };
    }
    if let Err(error) = speaker::save_voices(&ctx.cfg.voices_path(), ctx.voices) {
        return Response::Error { error };
    }
    let infos: Vec<VoiceProfileInfo> = ctx.voices.iter().map(VoiceProfile::info).collect();
    ctx.hub.broadcast(&DaemonEvent::VoicesChanged { voices: infos });
    ctx.hub.broadcast(&DaemonEvent::SettingsChanged {
        settings: build_settings_ctx(ctx),
    });
    Response::Ok {
        message: Some(format!("deleted voiceprint '{}'", name.trim())),
        state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
    }
}

pub(super) fn handle_rename_speaker(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    id: u64,
    from: &str,
    to: &str,
    learn_voice: bool,
    state: DictationState,
) -> Response {
    let from = from.trim();
    let to = to.trim();
    if from.is_empty() || to.is_empty() {
        return Response::Error {
            error: "speaker names cannot be empty".to_string(),
        };
    }
    let Some(entry) = ctx.history.iter_mut().find(|e| e.id == id) else {
        return Response::Error {
            error: format!("history entry {id} not found"),
        };
    };

    let old_text = entry.text.clone();
    entry.text = rename_speaker_in_text(&entry.text, from, to);
    let mut learned = false;
    if let Some(emb) = entry.speaker_embeddings.remove(from) {
        if learn_voice {
            if ctx.voices_save_blocked {
                ctx.hub.broadcast(&DaemonEvent::Error {
                    message: "Skipped saving voiceprint: voices.json is blocked due to an earlier error".to_string(),
                });
            } else {
                speaker::upsert_voice(ctx.voices, to, emb.clone());
                if let Err(e) = speaker::save_voices(&ctx.cfg.voices_path(), ctx.voices) {
                    eprintln!("[daemon] warning: failed saving learned voiceprint: {e}");
                } else {
                    learned = true;
                }
            }
        }
        entry.speaker_embeddings.insert(to.to_string(), emb);
    }
    if let Some(ref path_str) = entry.archive_file
        && let Err(e) = archive::rename_speaker_in_file_scoped(
            Path::new(path_str),
            entry.entry_uid.as_deref(),
            id,
            &old_text,
            from,
            to,
        )
    {
        eprintln!("[daemon] warning: failed updating speaker in archive file: {e}");
        ctx.hub.broadcast(&DaemonEvent::Error {
            message: format!("Archive speaker rename failed: {e}"),
        });
    }
    if ctx.cfg.archive.persist_history {
        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
    }
    if learned {
        let infos: Vec<VoiceProfileInfo> = ctx.voices.iter().map(VoiceProfile::info).collect();
        ctx.hub.broadcast(&DaemonEvent::VoicesChanged { voices: infos });
        ctx.hub.broadcast(&DaemonEvent::SettingsChanged {
            settings: build_settings_ctx(ctx),
        });
    }
    ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
        history: wire_history(ctx.history),
    });
    Response::Ok {
        message: Some(format!("renamed '{from}' -> '{to}'")),
        state: Some(Box::new(build_status_ctx(state, ctx, store))),
    }
}

pub(super) fn handle_copy_ai_prompt(
    cfg: &Config,
    id: u64,
    history: &VecDeque<HistoryEntry>,
) -> Response {
    let Some(entry) = history.iter().find(|e| e.id == id) else {
        return Response::Error {
            error: format!("history entry {id} not found"),
        };
    };
    let prompt = ai::build_prompt_with_attachments(
        &cfg.ai.prompt_template,
        &entry.text,
        &entry.attachments,
        &entry.lang,
    );
    match clipboard::write_text(&prompt, false) {
        Ok(()) => Response::Ok {
            message: Some("copied AI cleanup prompt to clipboard".to_string()),
            state: None,
        },
        Err(error) => Response::Error { error },
    }
}

pub(super) fn handle_clean_with_ai(
    cfg: &Config,
    id: u64,
    history: &VecDeque<HistoryEntry>,
    hub: &SubscriberHub,
    msg_tx: &mpsc::Sender<DaemonMsg>,
    cancel_slot: &Arc<Mutex<Option<Arc<AtomicBool>>>>,
) -> Response {
    let Some(cmd) = cfg
        .ai
        .cleanup_command
        .clone()
        .filter(|s| !s.trim().is_empty())
    else {
        return Response::Error {
            error: "set an AI cleanup command in Settings first (or use Copy AI Prompt)".to_string(),
        };
    };
    let Some(entry) = history.iter().find(|e| e.id == id).cloned() else {
        return Response::Error {
            error: format!("history entry {id} not found"),
        };
    };

    let archive_dir = cfg.archive_dir();
    let prompt_template = cfg.ai.prompt_template.clone();
    let vision_model = cfg.ai.vision_model.clone();
    let ai_hub = hub.clone();
    let tx = msg_tx.clone();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut guard) = cancel_slot.lock() {
        if let Some(prev) = guard.take() {
            prev.store(true, Ordering::Relaxed);
        }
        *guard = Some(Arc::clone(&cancel_flag));
    }
    let slot_clear = Arc::clone(cancel_slot);

    thread::Builder::new()
        .name(format!("ai-clean-{id}"))
        .spawn(move || {
            let clear_slot = || {
                if let Ok(mut guard) = slot_clear.lock()
                    && guard.as_ref().is_some_and(|f| Arc::ptr_eq(f, &cancel_flag))
                {
                    *guard = None;
                }
            };

            let included_indices: Vec<usize> = entry
                .attachments
                .iter()
                .enumerate()
                .filter(|(_, a)| a.include_in_ai)
                .map(|(i, _)| i)
                .collect();

            // Backward-compatible fast path when no attachments are included.
            if included_indices.is_empty() {
                ai_hub.broadcast(&DaemonEvent::AiCleanupProgress {
                    id,
                    stage: "cleanup".to_string(),
                    message: "Running AI cleanup…".to_string(),
                    current: 1,
                    total: 1,
                });
                let (prompt, is_default_prompt, header_bytes) =
                    ai::build_prompt_with_meta(&prompt_template, &entry.text, &entry.lang);
                let meta = ai::AiCleanupMeta {
                    lang: &entry.lang,
                    entry_id: id,
                    is_default_prompt,
                    header_bytes,
                    ..Default::default()
                };
                let run_res = ai::run_cleanup_command_cancelable(
                    &cmd,
                    &prompt,
                    &meta,
                    Some(Arc::clone(&cancel_flag)),
                    ai::DEFAULT_CLEANUP_TIMEOUT,
                );
                clear_slot();
                match run_res {
                    Ok(cleaned) => {
                        let parsed = ai::parse_cleanup_output(&cleaned, &cmd);
                        let is_compare = parsed.variants.len() > 1
                            || !parsed.warnings.is_empty()
                            || cmd.split_whitespace().any(|t| t == "--compare");
                        let save_label = if is_compare {
                            "compare".to_string()
                        } else {
                            parsed
                                .variants
                                .first()
                                .map(|v| v.label.clone())
                                .unwrap_or_default()
                        };
                        let saved = archive::save_cleaned_markdown_for_entry(
                            entry.archive_file.as_deref(),
                            &archive_dir,
                            id,
                            entry.entry_uid.as_deref(),
                            &save_label,
                            &cleaned,
                        )
                        .ok()
                        .map(|p| p.to_string_lossy().into_owned());
                        if !is_compare {
                            let _ = clipboard::write_text(&cleaned, false);
                        }
                        let _ = tx.send(DaemonMsg::AiSummaryFingerprintUpdated {
                            entry_id: id,
                            fingerprint: String::new(),
                        });
                        ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                            id,
                            cleaned_text: cleaned,
                            variants: parsed.variants,
                            is_comparison: is_compare,
                            warnings: parsed.warnings,
                            vision_duration_secs: None,
                            saved_file: saved,
                            error: None,
                        });
                    }
                    Err(err) => {
                        ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                            id,
                            cleaned_text: String::new(),
                            variants: Vec::new(),
                            is_comparison: false,
                            warnings: Vec::new(),
                            vision_duration_secs: None,
                            saved_file: None,
                            error: Some(err.clone()),
                        });
                        if !err.contains("cancelled") {
                            ai_hub.broadcast(&DaemonEvent::Error { message: err });
                        }
                    }
                }
                return;
            }

            // === Phase 2 + 3: Visual Analysis (once) -> Speech Cleanup -> Combined Visual Summary ===
            let mut working_atts = entry.attachments.clone();
            let att_dir = entry
                .attachments_dir
                .as_deref()
                .map(PathBuf::from)
                .or_else(|| {
                    entry
                        .archive_file
                        .as_deref()
                        .map(|f| attachments::attachments_dir_for_meeting(Path::new(f)))
                })
                .unwrap_or_else(|| archive_dir.join(format!("meeting_{id}_attachments")));

            let mut cache = attachments::load_analysis_cache(&att_dir);
            let mut cache_dirty = false;
            let mut vision_secs_total: f32 = 0.0;
            let mut extra_warnings: Vec<String> = Vec::new();
            let mut checked_vision_status = false;
            let total_inc = included_indices.len();

            // Stage 1: Sequential Qwen3-VL analysis (runs ONCE before loading text models!).
            for (step_idx, &att_idx) in included_indices.iter().enumerate() {
                if cancel_flag.load(Ordering::Relaxed) {
                    clear_slot();
                    ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                        id,
                        cleaned_text: String::new(),
                        variants: Vec::new(),
                        is_comparison: false,
                        warnings: Vec::new(),
                        vision_duration_secs: None,
                        saved_file: None,
                        error: Some("AI cleanup cancelled".to_string()),
                    });
                    return;
                }
                let att = &mut working_atts[att_idx];
                // Reuse user-edited or matching cached analysis without re-running Qwen3-VL!
                let already_valid = att.analysis.as_ref().is_some_and(|a| {
                    a.user_edited
                        || (a.image_sha256 == att.sha256
                            && a.model_id == vision_model
                            && a.prompt_version == vision::VISION_PROMPT_VERSION)
                });
                if already_valid {
                    att.status = AttachmentStatus::Analyzed;
                    continue;
                }
                let ckey = attachments::cache_key(
                    &att.sha256,
                    &vision_model,
                    vision::VISION_PROMPT_VERSION,
                );
                if let Some(cached) = cache.entries.get(&ckey) {
                    att.analysis = Some(cached.clone());
                    att.status = AttachmentStatus::Analyzed;
                    att.error = None;
                    let _ = tx.send(DaemonMsg::AttachmentAnalyzed {
                        target_entry_id: Some(id),
                        attachment_id: att.id.clone(),
                        result: Ok(cached.clone()),
                    });
                    continue;
                }

                // Non-blocking VRAM readiness check once before the first uncached vision call.
                if !checked_vision_status {
                    checked_vision_status = true;
                    if let Some(vwarn) = attachments_io::check_local_vision_status() {
                        extra_warnings.push(format!("Vision VRAM notice: {vwarn}"));
                        ai_hub.broadcast(&DaemonEvent::AiCleanupProgress {
                            id,
                            stage: "vision".to_string(),
                            message: format!(
                                "Analyzing attachment {} of {} (VRAM limited)…",
                                step_idx + 1,
                                total_inc
                            ),
                            current: step_idx + 1,
                            total: total_inc,
                        });
                    }
                }

                ai_hub.broadcast(&DaemonEvent::AiCleanupProgress {
                    id,
                    stage: "vision".to_string(),
                    message: format!("Analyzing attachment {} of {}…", step_idx + 1, total_inc),
                    current: step_idx + 1,
                    total: total_inc,
                });

                let vis_res = attachments::safe_attachment_path(&att_dir, &att.filename)
                    .and_then(|img_path| {
                        attachments_io::prepare_image_for_vision(&img_path, &att.mime_type)
                    })
                    .and_then(|(bytes, mime)| {
                        vision::client::analyze_attachment(
                            &bytes,
                            &mime,
                            att,
                            Some(&vision_model),
                            None,
                            Some(Arc::clone(&cancel_flag)),
                        )
                    });

                match vis_res {
                    Ok(analysis) => {
                        vision_secs_total += analysis.duration_secs.unwrap_or(0.0);
                        cache.entries.insert(ckey, analysis.clone());
                        cache_dirty = true;
                        att.analysis = Some(analysis.clone());
                        att.status = AttachmentStatus::Analyzed;
                        att.error = None;
                        let _ = tx.send(DaemonMsg::AttachmentAnalyzed {
                            target_entry_id: Some(id),
                            attachment_id: att.id.clone(),
                            result: Ok(analysis),
                        });
                    }
                    Err(err) => {
                        if err.contains("cancelled") {
                            clear_slot();
                            ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                                id,
                                cleaned_text: String::new(),
                                variants: Vec::new(),
                                is_comparison: false,
                                warnings: Vec::new(),
                                vision_duration_secs: None,
                                saved_file: None,
                                error: Some(err),
                            });
                            return;
                        }
                        att.status = AttachmentStatus::Failed;
                        att.error = Some(err.clone());
                        extra_warnings.push(format!(
                            "Vision analysis failed for '{}' ({}): {}",
                            att.title,
                            tiny_dictate_core::speaker::format_mmss(att.timestamp_secs),
                            err
                        ));
                        let _ = tx.send(DaemonMsg::AttachmentAnalyzed {
                            target_entry_id: Some(id),
                            attachment_id: att.id.clone(),
                            result: Err(err),
                        });
                    }
                }
            }
            if cache_dirty {
                let _ = attachments::save_analysis_cache(&att_dir, &cache);
            }

            // Stage 2: Split speech & attachment anchors, then choose single-pass Visual Evidence v1
            // (for the managed cleanup helper + default prompt + reviewed evidence) OR fallback path.
            let (speech_only, anchors) = attachments::split_speech_and_attachments(&entry.text);
            let (prompt, is_default_prompt, header_bytes) =
                ai::build_prompt_with_meta(&prompt_template, &speech_only, &entry.lang);
            let snapshot_v1 = ai::project_visual_evidence_v1(&working_atts);
            let mut warnings = extra_warnings;
            let mut has_compare_warning = false;

            let use_visual_v1 = ai::is_managed_cleanup_helper(&cmd)
                && is_default_prompt
                && !snapshot_v1.attachments.is_empty();

            let final_variants: Vec<AiCleanupVariant> = if use_visual_v1 {
                // Single-pass Visual Evidence v1: private 0600 RAII temp file, one helper invocation
                // per cleanup (each model loads once in single, 4-model, and 5-model compare modes!).
                ai_hub.broadcast(&DaemonEvent::AiCleanupProgress {
                    id,
                    stage: "summary".to_string(),
                    message: "Generating cleaned transcript & visual summary…".to_string(),
                    current: 1,
                    total: 1,
                });
                let ev_file = match ai::VisualEvidenceTempFile::create(&snapshot_v1) {
                    Ok(f) => f,
                    Err(err) => {
                        clear_slot();
                        ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                            id,
                            cleaned_text: String::new(),
                            variants: Vec::new(),
                            is_comparison: false,
                            warnings,
                            vision_duration_secs: (vision_secs_total > 0.0)
                                .then_some(vision_secs_total),
                            saved_file: None,
                            error: Some(err.clone()),
                        });
                        ai_hub.broadcast(&DaemonEvent::Error { message: err });
                        return;
                    }
                };
                let v1_meta = ai::AiCleanupMeta {
                    lang: &entry.lang,
                    entry_id: id,
                    is_default_prompt: true,
                    header_bytes,
                    visual_evidence_file: Some(ev_file.path()),
                    visual_evidence_version: Some(ai::VISUAL_EVIDENCE_SCHEMA_VERSION),
                };
                let run_res = ai::run_cleanup_command_cancelable(
                    &cmd,
                    &prompt,
                    &v1_meta,
                    Some(Arc::clone(&cancel_flag)),
                    ai::DEFAULT_CLEANUP_TIMEOUT,
                );
                // Explicitly unlink the private 0600 snapshot right after child exits (also runs on Drop).
                drop(ev_file);

                match run_res {
                    Ok(raw_v1_out) => {
                        let parsed = ai::parse_cleanup_output(&raw_v1_out, &cmd);
                        match ai::restore_visual_v1_variants(parsed, &anchors) {
                            Ok((restored_vars, cmp_warnings)) => {
                                if !cmp_warnings.is_empty() {
                                    has_compare_warning = true;
                                }
                                warnings.extend(cmp_warnings);
                                restored_vars
                            }
                            Err(err) => {
                                clear_slot();
                                ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                                    id,
                                    cleaned_text: String::new(),
                                    variants: Vec::new(),
                                    is_comparison: false,
                                    warnings,
                                    vision_duration_secs: (vision_secs_total > 0.0)
                                        .then_some(vision_secs_total),
                                    saved_file: None,
                                    error: Some(err.clone()),
                                });
                                ai_hub.broadcast(&DaemonEvent::Error { message: err });
                                return;
                            }
                        }
                    }
                    Err(err) => {
                        clear_slot();
                        ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                            id,
                            cleaned_text: String::new(),
                            variants: Vec::new(),
                            is_comparison: false,
                            warnings,
                            vision_duration_secs: (vision_secs_total > 0.0)
                                .then_some(vision_secs_total),
                            saved_file: None,
                            error: Some(err.clone()),
                        });
                        if !err.contains("cancelled") {
                            ai_hub.broadcast(&DaemonEvent::Error { message: err });
                        }
                        return;
                    }
                }
            } else {
                // Fallback path: custom prompts, third-party commands, or zero usable visual evidence.
                ai_hub.broadcast(&DaemonEvent::AiCleanupProgress {
                    id,
                    stage: "cleanup".to_string(),
                    message: "Cleaning spoken transcript…".to_string(),
                    current: 1,
                    total: 2,
                });
                let speech_variants: Vec<AiCleanupVariant>;
                if speech_only.trim().is_empty() {
                    speech_variants = Vec::new();
                } else {
                    let meta = ai::AiCleanupMeta {
                        lang: &entry.lang,
                        entry_id: id,
                        is_default_prompt,
                        header_bytes,
                        visual_evidence_file: None,
                        visual_evidence_version: None,
                    };
                    match ai::run_cleanup_command_cancelable(
                        &cmd,
                        &prompt,
                        &meta,
                        Some(Arc::clone(&cancel_flag)),
                        ai::DEFAULT_CLEANUP_TIMEOUT,
                    ) {
                        Ok(raw_speech_out) => {
                            let parsed = ai::parse_cleanup_output(&raw_speech_out, &cmd);
                            if !parsed.warnings.is_empty() {
                                has_compare_warning = true;
                            }
                            warnings.extend(parsed.warnings);
                            speech_variants = parsed.variants;
                        }
                        Err(err) => {
                            clear_slot();
                            ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                                id,
                                cleaned_text: String::new(),
                                variants: Vec::new(),
                                is_comparison: false,
                                warnings,
                                vision_duration_secs: (vision_secs_total > 0.0)
                                    .then_some(vision_secs_total),
                                saved_file: None,
                                error: Some(err.clone()),
                            });
                            if !err.contains("cancelled") {
                                ai_hub.broadcast(&DaemonEvent::Error { message: err });
                            }
                            return;
                        }
                    }
                }

                let has_visual_evidence = !snapshot_v1.attachments.is_empty();
                if has_visual_evidence {
                    ai_hub.broadcast(&DaemonEvent::AiCleanupProgress {
                        id,
                        stage: "summary".to_string(),
                        message: "Generating combined visual meeting summary…".to_string(),
                        current: 2,
                        total: 2,
                    });
                    let summary_prompt = ai::build_combined_visual_summary_prompt(
                        &entry.text,
                        &working_atts,
                        &entry.lang,
                    );
                    let custom_meta = ai::AiCleanupMeta {
                        lang: &entry.lang,
                        entry_id: id,
                        is_default_prompt: false,
                        header_bytes: None,
                        visual_evidence_file: None,
                        visual_evidence_version: None,
                    };
                    match ai::run_cleanup_command_cancelable(
                        &cmd,
                        &summary_prompt,
                        &custom_meta,
                        Some(Arc::clone(&cancel_flag)),
                        ai::DEFAULT_CLEANUP_TIMEOUT,
                    ) {
                        Ok(raw_sum_out) => {
                            let parsed_sum = ai::parse_cleanup_output(&raw_sum_out, &cmd);
                            if !parsed_sum.warnings.is_empty() {
                                has_compare_warning = true;
                            }
                            warnings.extend(parsed_sum.warnings);
                            if speech_variants.is_empty() {
                                parsed_sum
                                    .variants
                                    .into_iter()
                                    .map(|mut sv| {
                                        let att_md =
                                            attachments::reinsert_attachment_blocks("", &anchors);
                                        sv.text = ai::assemble_combined_meeting_markdown(
                                            &sv.text, &att_md,
                                        );
                                        sv
                                    })
                                    .collect()
                            } else {
                                let mut merged = Vec::with_capacity(speech_variants.len());
                                for sv in &speech_variants {
                                    let slug = ai::variant_file_slug(&sv.label);
                                    let sum_match = parsed_sum.variants.iter().find(|v| {
                                        v.label == sv.label
                                            || (!slug.is_empty()
                                                && ai::variant_file_slug(&v.label) == slug)
                                    });
                                    let speech_body =
                                        ai::strip_speech_only_summary_prefix(&sv.text);
                                    let transcript_with_atts =
                                        attachments::reinsert_attachment_blocks(
                                            &speech_body,
                                            &anchors,
                                        );
                                    if let Some(sm) = sum_match {
                                        let combined = ai::assemble_combined_meeting_markdown(
                                            &sm.text,
                                            &transcript_with_atts,
                                        );
                                        let combined_secs = match (sv.duration_secs, sm.duration_secs)
                                        {
                                            (Some(a), Some(b)) => Some(a + b),
                                            (Some(a), None) => Some(a),
                                            (None, Some(b)) => Some(b),
                                            (None, None) => None,
                                        };
                                        merged.push(AiCleanupVariant {
                                            label: sv.label.clone(),
                                            duration_secs: combined_secs,
                                            text: combined,
                                        });
                                    } else {
                                        merged.push(AiCleanupVariant {
                                            label: sv.label.clone(),
                                            duration_secs: sv.duration_secs,
                                            text: transcript_with_atts,
                                        });
                                    }
                                }
                                merged
                            }
                        }
                        Err(err) => {
                            if err.contains("cancelled") {
                                clear_slot();
                                ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                                    id,
                                    cleaned_text: String::new(),
                                    variants: Vec::new(),
                                    is_comparison: false,
                                    warnings,
                                    vision_duration_secs: (vision_secs_total > 0.0)
                                        .then_some(vision_secs_total),
                                    saved_file: None,
                                    error: Some(err),
                                });
                                return;
                            }
                            warnings.push(format!(
                                "Combined visual summary pass failed (falling back to cleaned transcript): {err}"
                            ));
                            speech_variants
                                .into_iter()
                                .map(|mut sv| {
                                    sv.text =
                                        attachments::reinsert_attachment_blocks(&sv.text, &anchors);
                                    sv
                                })
                                .collect()
                        }
                    }
                } else {
                    speech_variants
                        .into_iter()
                        .map(|mut sv| {
                            sv.text = attachments::reinsert_attachment_blocks(&sv.text, &anchors);
                            sv
                        })
                        .collect()
                }
            };

            clear_slot();

            let is_compare = final_variants.len() > 1
                || has_compare_warning
                || cmd.split_whitespace().any(|t| t == "--compare");
            let full_markdown = if is_compare {
                let mut sections: Vec<String> = final_variants
                    .iter()
                    .map(|v| {
                        let safe = v.text.replace("\n\n---\n\n", "\n\n***\n\n");
                        if let Some(secs) = v.duration_secs {
                            format!("# {} ({secs:.1} s)\n\n{safe}", v.label)
                        } else {
                            format!("# {} (0.0 s)\n\n{safe}", v.label)
                        }
                    })
                    .collect();
                for w in &warnings {
                    sections.push(format!("> Comparison incomplete. {w}"));
                }
                sections.join("\n\n---\n\n")
            } else {
                final_variants
                    .first()
                    .map(|v| v.text.clone())
                    .unwrap_or_default()
            };

            let save_label = if is_compare {
                "compare".to_string()
            } else {
                final_variants
                    .first()
                    .map(|v| v.label.clone())
                    .unwrap_or_default()
            };
            let saved = archive::save_cleaned_markdown_for_entry(
                entry.archive_file.as_deref(),
                &archive_dir,
                id,
                entry.entry_uid.as_deref(),
                &save_label,
                &full_markdown,
            )
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
            if !is_compare && !full_markdown.is_empty() {
                let _ = clipboard::write_text(&full_markdown, false);
            }

            let fp = attachments::attachments_fingerprint(&working_atts);
            let _ = tx.send(DaemonMsg::AiSummaryFingerprintUpdated {
                entry_id: id,
                fingerprint: fp,
            });

            ai_hub.broadcast(&DaemonEvent::AiCleanupFinished {
                id,
                cleaned_text: full_markdown,
                variants: final_variants,
                is_comparison: is_compare,
                warnings,
                vision_duration_secs: (vision_secs_total > 0.0).then_some(vision_secs_total),
                saved_file: saved,
                error: None,
            });
        })
        .ok();

    Response::Ok {
        message: Some(format!("cleaning entry {id} with AI...")),
        state: None,
    }
}

/// Spawns KDE Spectacle region capture in the background (recording `timestamp_secs` BEFORE capture).
pub(super) fn spawn_capture_screenshot(
    target_entry_id: Option<u64>,
    timestamp_secs: f32,
    title: Option<String>,
    comment: Option<String>,
    msg_tx: &mpsc::Sender<DaemonMsg>,
) {
    let tx = msg_tx.clone();
    thread::Builder::new()
        .name("capture-screenshot".into())
        .spawn(move || match attachments_io::capture_spectacle_region() {
            Ok(Some(raw)) => match attachments_io::prepare_image_for_archive(&raw) {
                Ok((prepared_bytes, thumbnail_bytes, already_sanitized)) => {
                    let default_title = title.or_else(|| {
                        Some(format!(
                            "Screenshot [{}]",
                            tiny_dictate_core::speaker::format_mmss(timestamp_secs)
                        ))
                    });
                    let _ = tx.send(DaemonMsg::AttachmentReady {
                        target_entry_id,
                        timestamp_secs,
                        original_filename: Some("screenshot.png".to_string()),
                        title: default_title,
                        comment,
                        prepared_bytes,
                        thumbnail_bytes,
                        already_sanitized,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DaemonMsg::AttachmentCaptureError { message: e });
                }
            },
            Ok(None) => {} // User pressed Esc in Spectacle
            Err(e) => {
                let _ = tx.send(DaemonMsg::AttachmentCaptureError { message: e });
            }
        })
        .ok();
}

/// Spawns image attachment from explicit paths or KDE `kdialog` multi-file picker.
pub(super) fn spawn_attach_images(
    target_entry_id: Option<u64>,
    paths: Vec<String>,
    timestamp_secs: f32,
    title: Option<String>,
    comment: Option<String>,
    msg_tx: &mpsc::Sender<DaemonMsg>,
) {
    let tx = msg_tx.clone();
    thread::Builder::new()
        .name("attach-images".into())
        .spawn(move || {
            let file_paths: Vec<PathBuf> = if paths.is_empty() {
                match attachments_io::pick_image_files_kdialog() {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = tx.send(DaemonMsg::AttachmentCaptureError { message: e });
                        return;
                    }
                }
            } else {
                paths.into_iter().map(PathBuf::from).collect()
            };

            let single_file = file_paths.len() == 1;
            for path in file_paths {
                let raw = match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = tx.send(DaemonMsg::AttachmentCaptureError {
                            message: format!("failed reading {}: {e}", path.display()),
                        });
                        continue;
                    }
                };
                match attachments_io::prepare_image_for_archive(&raw) {
                    Ok((prepared_bytes, thumbnail_bytes, already_sanitized)) => {
                        let orig = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(str::to_string);
                        let item_title = if single_file { title.clone() } else { None };
                        let _ = tx.send(DaemonMsg::AttachmentReady {
                            target_entry_id,
                            timestamp_secs,
                            original_filename: orig,
                            title: item_title,
                            comment: comment.clone(),
                            prepared_bytes,
                            thumbnail_bytes,
                            already_sanitized,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(DaemonMsg::AttachmentCaptureError {
                            message: format!("{}: {e}", path.display()),
                        });
                    }
                }
            }
        })
        .ok();
}

/// Spawns Wayland clipboard image paste in the background (non-blocking).
pub(super) fn spawn_paste_clipboard_image(
    target_entry_id: Option<u64>,
    timestamp_secs: f32,
    title: Option<String>,
    comment: Option<String>,
    msg_tx: &mpsc::Sender<DaemonMsg>,
) {
    let tx = msg_tx.clone();
    thread::Builder::new()
        .name("paste-image".into())
        .spawn(move || match attachments_io::read_clipboard_image() {
            Ok((raw, orig_name)) => match attachments_io::prepare_image_for_archive(&raw) {
                Ok((prepared_bytes, thumbnail_bytes, already_sanitized)) => {
                    let default_title = title.or_else(|| {
                        Some(format!(
                            "Clipboard image [{}]",
                            tiny_dictate_core::speaker::format_mmss(timestamp_secs)
                        ))
                    });
                    let _ = tx.send(DaemonMsg::AttachmentReady {
                        target_entry_id,
                        timestamp_secs,
                        original_filename: Some(orig_name.to_string()),
                        title: default_title,
                        comment,
                        prepared_bytes,
                        thumbnail_bytes,
                        already_sanitized,
                    });
                }
                Err(e) => {
                    let _ = tx.send(DaemonMsg::AttachmentCaptureError { message: e });
                }
            },
            Err(e) => {
                let _ = tx.send(DaemonMsg::AttachmentCaptureError { message: e });
            }
        })
        .ok();
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_attachment_to_history(
    ctx: &mut DaemonCtx<'_>,
    entry_id: u64,
    timestamp_secs: f32,
    original_filename: Option<&str>,
    title: Option<&str>,
    comment: Option<&str>,
    prepared_bytes: &[u8],
    thumbnail_bytes: Option<&[u8]>,
    already_sanitized: bool,
) -> Result<MeetingAttachment, String> {
    let archive_dir = ctx.cfg.archive_dir();
    let entry = ctx
        .history
        .iter_mut()
        .find(|h| h.id == entry_id)
        .ok_or_else(|| format!("history entry {entry_id} not found"))?;

    let att_dir = if let Some(ref d) = entry.attachments_dir {
        PathBuf::from(d)
    } else if let Some(ref f) = entry.archive_file {
        attachments::attachments_dir_for_meeting(Path::new(f))
    } else {
        archive_dir.join(format!("entry_{entry_id}_attachments"))
    };

    let att = attachments::store_attachment_bytes(
        &att_dir,
        prepared_bytes,
        already_sanitized,
        thumbnail_bytes,
        timestamp_secs,
        original_filename,
        title,
        comment,
    )?;

    entry.attachments_dir = Some(att_dir.to_string_lossy().into_owned());
    entry.attachments.push(att.clone());
    attachments::save_metadata(&att_dir, &entry.attachments)?;
    entry.text = attachments::upsert_attachment_in_markdown_text(&entry.text, &att);

    if let Some(ref f) = entry.archive_file
        && let Ok(raw_md) = fs::read_to_string(f)
        && !raw_md.starts_with("# Dictations — ")
    {
        let updated_md = attachments::upsert_attachment_in_markdown_text(&raw_md, &att);
        let _ = archive::atomic_write_file(Path::new(f), &updated_md);
    }

    let updated_atts = entry.attachments.clone();
    let updated_dir = entry.attachments_dir.clone();
    if ctx.cfg.archive.persist_history {
        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
    }
    ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
        entry_id: Some(entry_id),
        attachments_dir: updated_dir,
        attachments: updated_atts,
    });
    ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
        history: wire_history(ctx.history),
    });
    Ok(att)
}

pub(super) fn handle_update_history_attachment(
    ctx: &mut DaemonCtx<'_>,
    entry_id: u64,
    attachment_id: &str,
    patch: AttachmentPatch,
) -> Response {
    let Some(entry) = ctx.history.iter_mut().find(|h| h.id == entry_id) else {
        return Response::Error {
            error: format!("history entry {entry_id} not found"),
        };
    };
    let Some(att) = entry.attachments.iter_mut().find(|a| a.id == attachment_id) else {
        return Response::Error {
            error: format!("attachment '{attachment_id}' not found"),
        };
    };
    attachments::apply_patch(att, &patch);
    let updated = att.clone();
    if let Some(ref d) = entry.attachments_dir
        && let Err(e) = attachments::save_metadata(Path::new(d), &entry.attachments)
    {
        return Response::Error { error: e };
    }
    entry.text = attachments::upsert_attachment_in_markdown_text(&entry.text, &updated);
    if let Some(ref f) = entry.archive_file
        && let Ok(raw_md) = fs::read_to_string(f)
        && !raw_md.starts_with("# Dictations — ")
    {
        let updated_md = attachments::upsert_attachment_in_markdown_text(&raw_md, &updated);
        let _ = archive::atomic_write_file(Path::new(f), &updated_md);
    }
    let updated_atts = entry.attachments.clone();
    let updated_dir = entry.attachments_dir.clone();
    if ctx.cfg.archive.persist_history {
        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
    }
    ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
        entry_id: Some(entry_id),
        attachments_dir: updated_dir,
        attachments: updated_atts,
    });
    ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
        history: wire_history(ctx.history),
    });
    Response::Ok {
        message: Some("attachment updated".to_string()),
        state: None,
    }
}

pub(super) fn handle_remove_history_attachment(
    ctx: &mut DaemonCtx<'_>,
    entry_id: u64,
    attachment_id: &str,
) -> Response {
    let Some(entry) = ctx.history.iter_mut().find(|h| h.id == entry_id) else {
        return Response::Error {
            error: format!("history entry {entry_id} not found"),
        };
    };
    let Some(pos) = entry.attachments.iter().position(|a| a.id == attachment_id) else {
        return Response::Error {
            error: format!("attachment '{attachment_id}' not found"),
        };
    };
    let removed = entry.attachments.remove(pos);
    if let Some(ref d) = entry.attachments_dir {
        attachments::remove_attachment_files(Path::new(d), &removed);
        let _ = attachments::save_metadata(Path::new(d), &entry.attachments);
    }
    entry.text = attachments::remove_attachment_from_markdown_text(&entry.text, &removed.relative_path);
    if let Some(ref f) = entry.archive_file
        && let Ok(raw_md) = fs::read_to_string(f)
        && !raw_md.starts_with("# Dictations — ")
    {
        let updated_md =
            attachments::remove_attachment_from_markdown_text(&raw_md, &removed.relative_path);
        let _ = archive::atomic_write_file(Path::new(f), &updated_md);
    }
    let updated_atts = entry.attachments.clone();
    let updated_dir = entry.attachments_dir.clone();
    if ctx.cfg.archive.persist_history {
        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
    }
    ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
        entry_id: Some(entry_id),
        attachments_dir: updated_dir,
        attachments: updated_atts,
    });
    ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
        history: wire_history(ctx.history),
    });
    Response::Ok {
        message: Some("attachment removed (original source image untouched)".to_string()),
        state: None,
    }
}

pub(super) fn spawn_single_attachment_analysis(
    target_entry_id: Option<u64>,
    att_dir: PathBuf,
    att: MeetingAttachment,
    vision_model: String,
    force: bool,
    msg_tx: &mpsc::Sender<DaemonMsg>,
) {
    let tx = msg_tx.clone();
    thread::Builder::new()
        .name("vision-analyze".into())
        .spawn(move || {
            let ckey = attachments::cache_key(
                &att.sha256,
                &vision_model,
                vision::VISION_PROMPT_VERSION,
            );
            if !force {
                let cache = attachments::load_analysis_cache(&att_dir);
                if let Some(cached) = cache.entries.get(&ckey) {
                    let _ = tx.send(DaemonMsg::AttachmentAnalyzed {
                        target_entry_id,
                        attachment_id: att.id,
                        result: Ok(cached.clone()),
                    });
                    return;
                }
            }
            if let Some(vwarn) = attachments_io::check_local_vision_status() {
                let _ = tx.send(DaemonMsg::AttachmentCaptureError {
                    message: format!("Vision VRAM notice: {vwarn}"),
                });
            }
            let res = attachments::safe_attachment_path(&att_dir, &att.filename)
                .and_then(|img_path| {
                    attachments_io::prepare_image_for_vision(&img_path, &att.mime_type)
                })
                .and_then(|(bytes, mime)| {
                    vision::client::analyze_attachment(
                        &bytes,
                        &mime,
                        &att,
                        Some(&vision_model),
                        None,
                        None,
                    )
                });
            if let Ok(ref analysis) = res {
                let mut cache = attachments::load_analysis_cache(&att_dir);
                cache.entries.insert(ckey, analysis.clone());
                let _ = attachments::save_analysis_cache(&att_dir, &cache);
            }
            let _ = tx.send(DaemonMsg::AttachmentAnalyzed {
                target_entry_id,
                attachment_id: att.id,
                result: res,
            });
        })
        .ok();
}

pub(super) fn handle_analyze_history_attachment(
    ctx: &mut DaemonCtx<'_>,
    entry_id: u64,
    attachment_id: &str,
    force: bool,
) -> Response {
    let Some(entry) = ctx.history.iter_mut().find(|h| h.id == entry_id) else {
        return Response::Error {
            error: format!("history entry {entry_id} not found"),
        };
    };
    let att_dir = entry
        .attachments_dir
        .as_deref()
        .map(PathBuf::from)
        .or_else(|| {
            entry
                .archive_file
                .as_deref()
                .map(|f| attachments::attachments_dir_for_meeting(Path::new(f)))
        })
        .unwrap_or_else(|| ctx.cfg.archive_dir().join(format!("entry_{entry_id}_attachments")));
    let Some(att) = entry.attachments.iter_mut().find(|a| a.id == attachment_id) else {
        return Response::Error {
            error: format!("attachment '{attachment_id}' not found"),
        };
    };
    att.status = AttachmentStatus::Analyzing;
    att.error = None;
    let att_clone = att.clone();
    let updated_atts = entry.attachments.clone();
    let updated_dir = entry.attachments_dir.clone();
    ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
        entry_id: Some(entry_id),
        attachments_dir: updated_dir,
        attachments: updated_atts,
    });
    spawn_single_attachment_analysis(
        Some(entry_id),
        att_dir,
        att_clone,
        ctx.cfg.ai.vision_model.clone(),
        force,
        ctx.msg_tx,
    );
    Response::Ok {
        message: Some("analyzing attachment with local Qwen3-VL…".to_string()),
        state: None,
    }
}

pub(super) fn apply_attachment_analysis_to_history(
    ctx: &mut DaemonCtx<'_>,
    entry_id: u64,
    attachment_id: &str,
    result: Result<VisualAnalysis, String>,
) {
    let Some(entry) = ctx.history.iter_mut().find(|h| h.id == entry_id) else {
        return;
    };
    let Some(att) = entry.attachments.iter_mut().find(|a| a.id == attachment_id) else {
        return;
    };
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
    if let Some(ref d) = entry.attachments_dir {
        let _ = attachments::save_metadata(Path::new(d), &entry.attachments);
    }
    let updated_atts = entry.attachments.clone();
    let updated_dir = entry.attachments_dir.clone();
    if ctx.cfg.archive.persist_history {
        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
    }
    ctx.hub.broadcast(&DaemonEvent::AttachmentsUpdated {
        entry_id: Some(entry_id),
        attachments_dir: updated_dir,
        attachments: updated_atts,
    });
    ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
        history: wire_history(ctx.history),
    });
}

pub(super) fn handle_import_meeting_bundle(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    next_history_id: &mut u64,
    bundle_path: &str,
) -> Response {
    let archive_dir = ctx.cfg.archive_dir();
    match attachments_io::import_meeting_bundle(Path::new(bundle_path), &archive_dir) {
        Ok((md_path, att_dir, atts, body)) => {
            let id = *next_history_id;
            *next_history_id += 1;
            let entry = HistoryEntry {
                id,
                entry_uid: Some(archive::generate_entry_uid()),
                timestamp_ms: now_ms(),
                lang: "auto".to_string(),
                confidence: None,
                text: body,
                duration_secs: 0.0,
                decode_ms: 0,
                starred: false,
                archive_file: Some(md_path.to_string_lossy().into_owned()),
                speaker_embeddings: Default::default(),
                learnable_speakers: Vec::new(),
                attachments_dir: att_dir.map(|p| p.to_string_lossy().into_owned()),
                attachments: atts,
                last_ai_attachments_fingerprint: None,
            };
            if ctx.cfg.general.history_limit > 0 {
                while ctx.history.len() >= ctx.cfg.general.history_limit {
                    if let Some(idx) = ctx.history.iter().rposition(|e| !e.starred) {
                        ctx.history.remove(idx);
                    } else {
                        ctx.history.pop_back();
                    }
                }
                ctx.history.push_front(entry);
                if ctx.cfg.archive.persist_history {
                    let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
                }
            }
            ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
                history: wire_history(ctx.history),
            });
            Response::Ok {
                message: Some(format!("imported meeting bundle into {}", md_path.display())),
                state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
            }
        }
        Err(error) => Response::Error { error },
    }
}

pub(super) fn handle_cancel_ai_cleanup(
    cancel_slot: &Arc<Mutex<Option<Arc<AtomicBool>>>>,
) -> Response {
    if let Ok(mut guard) = cancel_slot.lock()
        && let Some(flag) = guard.take()
    {
        flag.store(true, Ordering::Relaxed);
        return Response::Ok {
            message: Some("cancelling AI cleanup...".to_string()),
            state: None,
        };
    }
    Response::Ok {
        message: Some("no active AI cleanup".to_string()),
        state: None,
    }
}

pub(super) fn handle_save_ai_result(
    cfg: &Config,
    id: u64,
    label: &str,
    text: &str,
    copy: bool,
    history: &VecDeque<HistoryEntry>,
    hub: &SubscriberHub,
) -> Response {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Response::Error {
            error: "cannot save empty AI result".to_string(),
        };
    }
    let target_entry = history.iter().find(|e| e.id == id);
    let raw_archive_file = target_entry.and_then(|e| e.archive_file.as_deref());
    let entry_uid = target_entry.and_then(|e| e.entry_uid.as_deref());
    let saved = match archive::save_cleaned_markdown_for_entry(
        raw_archive_file,
        &cfg.archive_dir(),
        id,
        entry_uid,
        label,
        trimmed,
    ) {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(error) => return Response::Error { error },
    };
    let copied = if copy {
        clipboard::write_text(trimmed, false).is_ok()
    } else {
        false
    };
    hub.broadcast(&DaemonEvent::AiResultSaved {
        id,
        label: label.to_string(),
        saved_file: saved.clone(),
        copied,
    });
    Response::Ok {
        message: Some(format!("saved {saved}")),
        state: None,
    }
}

pub(super) fn handle_update_settings(
    ctx: &mut DaemonCtx<'_>,
    store: &mut ModelStore,
    patch: SettingsPatch,
) -> Response {
    // Validate the ENTIRE SettingsPatch before mutating any field on `ctx.cfg`.
    let validated_layout = if let Some(ref layout) = patch.archive_layout {
        let l = layout.trim().to_ascii_lowercase();
        if l != "daily" && l != "per_entry" {
            return Response::Error {
                error: format!("invalid archive_layout '{l}' (expected: daily, per_entry)"),
            };
        }
        Some(l)
    } else {
        None
    };

    let validated_source = if let Some(ref src) = patch.audio_source {
        match CaptureSource::parse(src) {
            Ok(parsed) => Some(parsed.as_str().to_string()),
            Err(error) => return Response::Error { error },
        }
    } else {
        None
    };

    // Pre-load speaker model if enabling diarization and the model is already on disk,
    // so a load error rejects the whole patch cleanly without partial config mutation.
    let preloaded_speaker = if patch.diarization_enabled == Some(true)
        && ctx.speaker_model.is_none()
    {
        let model_path = ctx.cfg.models_dir().join(SPEAKER_MODEL_FILE);
        if model_path.exists() {
            match SpeakerModel::load(&model_path) {
                Ok(m) => Some(m),
                Err(error) => return Response::Error { error },
            }
        } else {
            None
        }
    } else {
        None
    };

    // Apply all validated mutations atomically.
    if let Some(v) = patch.archive_enabled {
        ctx.cfg.archive.enabled = v;
    }
    if let Some(dir) = patch.archive_dir {
        let trimmed = dir.trim();
        ctx.cfg.archive.dir = if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        };
    }
    if let Some(l) = validated_layout {
        ctx.cfg.archive.layout = l;
    }
    if let Some(min_c) = patch.archive_min_chars {
        ctx.cfg.archive.min_chars = min_c;
    }
    if let Some(v) = patch.persist_history {
        ctx.cfg.archive.persist_history = v;
        if v {
            let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
        }
    }
    if let Some(v) = patch.chimes_enabled {
        ctx.cfg.audio.chimes_enabled = v;
    }
    if let Some(v) = patch.chimes_volume {
        ctx.cfg.audio.chimes_volume = v.clamp(0.0, 1.0);
    }
    if let Some(v) = patch.restore_clipboard {
        ctx.cfg.output.restore_clipboard = v;
        ctx.output.set_restore_clipboard(v);
    }
    if let Some(v) = patch.auto_stop_on_eou {
        ctx.cfg.engine.auto_stop_on_eou = v;
        store.set_auto_stop_on_eou(v);
    }
    if let Some(v) = patch.trailing_space {
        ctx.cfg.pipeline.trailing_space = v;
        *ctx.pipeline = Pipeline::from_config(&ctx.cfg.pipeline);
    }
    if let Some(src) = validated_source {
        ctx.cfg.audio.source = src;
    }
    if let Some(v) = patch.meeting_mode {
        ctx.cfg.diarization.meeting_mode = v;
    }
    if let Some(t) = patch.speaker_threshold {
        ctx.cfg.diarization.similarity_threshold = t.clamp(0.25, 0.85);
    }
    if let Some(owner) = patch.owner_voice {
        let trimmed = owner.trim();
        ctx.cfg.diarization.owner_voice = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
    }
    if let Some(v) = patch.auto_adapt_owner {
        ctx.cfg.diarization.auto_adapt_owner = v;
    }
    if let Some(tpl) = patch.ai_prompt_template {
        ctx.cfg.ai.prompt_template = if tpl.trim().is_empty() {
            ai::DEFAULT_PROMPT_TEMPLATE.to_string()
        } else {
            tpl
        };
    }
    if let Some(cmd) = patch.ai_cleanup_command {
        let t = cmd.trim();
        ctx.cfg.ai.cleanup_command = if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        };
    }
    if let Some(v) = patch.auto_analyze_live {
        ctx.cfg.ai.auto_analyze_live = v;
    }
    if let Some(enabled) = patch.diarization_enabled {
        ctx.cfg.diarization.enabled = enabled;
        if enabled {
            if let Some(m) = preloaded_speaker {
                *ctx.speaker_model = Some(m);
            } else if ctx.speaker_model.is_none() && !*ctx.speaker_dl_in_flight {
                *ctx.speaker_dl_in_flight = true;
                let models_dir = ctx.cfg.models_dir();
                let dl_hub = ctx.hub.clone();
                let dl_tx = ctx.msg_tx.clone();
                dl_hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                    code: "speaker".to_string(),
                    pack: SPEAKER_MODEL_FILE.to_string(),
                    percent: 0,
                    done: false,
                    error: None,
                });
                thread::Builder::new()
                    .name("dl-speaker".into())
                    .spawn(move || {
                        let res = download_raw_url_with_progress(
                            &models_dir,
                            SPEAKER_MODEL_FILE,
                            SPEAKER_MODEL_URL,
                            |pct| {
                                dl_hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                                    code: "speaker".to_string(),
                                    pack: SPEAKER_MODEL_FILE.to_string(),
                                    percent: pct,
                                    done: false,
                                    error: None,
                                });
                            },
                        )
                        .map(|_| ());
                        let _ = dl_tx.send(DaemonMsg::SpeakerModelDownloaded { result: res });
                    })
                    .ok();
            }
        } else {
            *ctx.speaker_model = None;
        }
    }
    if let Some(enabled) = patch.portal_shortcuts_enabled {
        ctx.cfg.shortcuts.portal_enabled = enabled;
        if enabled {
            if ctx.portal.is_none() {
                *ctx.portal = Some(spawn_portal(ctx.cfg, ctx.msg_tx));
            }
        } else if let Some(p) = ctx.portal.take() {
            p.stop();
        }
    }

    if ctx.cfg.archive.enabled {
        let _ = std::fs::create_dir_all(ctx.cfg.archive_dir());
    }
    if let Err(e) = ctx.cfg.save(ctx.config_path) {
        eprintln!("[daemon] warning: could not save config: {e}");
    }

    let settings = build_settings_ctx(ctx);
    ctx.hub.broadcast(&DaemonEvent::SettingsChanged { settings });
    Response::Ok {
        message: Some("settings updated".to_string()),
        state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
    }
}

pub(super) fn finish_speaker_download(
    cfg: &Config,
    speaker_model: &mut Option<SpeakerModel>,
    voices: &[VoiceProfile],
    portal: Option<&PortalShortcuts>,
    hub: &SubscriberHub,
    result: Result<(), String>,
) {
    let loaded = result.and_then(|()| {
        let p = cfg.models_dir().join(SPEAKER_MODEL_FILE);
        SpeakerModel::load(&p)
    });
    match loaded {
        Ok(m) => {
            *speaker_model = Some(m);
            hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                code: "speaker".to_string(),
                pack: SPEAKER_MODEL_FILE.to_string(),
                percent: 100,
                done: true,
                error: None,
            });
            hub.broadcast(&DaemonEvent::SettingsChanged {
                settings: build_settings(cfg, speaker_model.as_ref(), voices, portal),
            });
        }
        Err(err) => {
            eprintln!("[daemon] speaker model setup failed: {err}");
            hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                code: "speaker".to_string(),
                pack: SPEAKER_MODEL_FILE.to_string(),
                percent: 0,
                done: true,
                error: Some(err.clone()),
            });
            hub.broadcast(&DaemonEvent::Error { message: err });
        }
    }
}

pub(super) fn handle_set_vocabulary(
    ctx: &mut DaemonCtx<'_>,
    store: &mut ModelStore,
    phrases: Vec<String>,
) -> Response {
    let mut cleaned: Vec<String> = Vec::new();
    for p in phrases {
        let t = p.trim();
        if !t.is_empty() && !cleaned.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            cleaned.push(t.to_string());
        }
    }
    ctx.cfg.engine.context_phrases = cleaned.clone();
    store.set_context_phrases(cleaned);
    if ctx.cfg.archive.enabled {
        let _ = std::fs::create_dir_all(ctx.cfg.archive_dir());
    }
    if let Err(e) = ctx.cfg.save(ctx.config_path) {
        eprintln!("[daemon] warning: could not save config: {e}");
    }
    let settings = build_settings_ctx(ctx);
    ctx.hub.broadcast(&DaemonEvent::SettingsChanged { settings });
    Response::Ok {
        message: Some("vocabulary updated".to_string()),
        state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
    }
}

fn remove_history_entry_and_optional_files(
    history: &mut VecDeque<HistoryEntry>,
    id: u64,
    archive_dir: &Path,
    delete_files: bool,
) -> Option<archive::DeleteArchiveOutcome> {
    let pos = history.iter().position(|e| e.id == id)?;
    let mut outcome = archive::DeleteArchiveOutcome::default();
    if let Some(removed) = history.remove(pos)
        && delete_files
    {
        outcome = match removed.archive_file.as_deref() {
            Some(f) => archive::remove_entry_archive_files(
                f,
                archive_dir,
                removed.entry_uid.as_deref(),
                removed.id,
                true,
            ),
            None => archive::remove_unarchived_entry_ai_copies(
                archive_dir,
                removed.entry_uid.as_deref(),
                true,
            ),
        };
    }
    Some(outcome)
}

pub(super) fn handle_delete_history(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    id: u64,
    delete_files: bool,
    state: DictationState,
) -> Response {
    if let Some(outcome) =
        remove_history_entry_and_optional_files(ctx.history, id, &ctx.cfg.archive_dir(), delete_files)
    {
        if ctx.cfg.archive.persist_history {
            let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
        }
        ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
            history: wire_history(ctx.history),
        });
        if !outcome.errors.is_empty() {
            let mut details = outcome.errors.join("; ");
            if !outcome.notices.is_empty() {
                details.push_str(". ");
                details.push_str(&outcome.notices.join(" "));
            }
            let msg = format!("Removed history entry {id}, but: {details}");
            ctx.hub.broadcast(&DaemonEvent::Error {
                message: msg.clone(),
            });
            return Response::Ok {
                message: Some(msg),
                state: Some(Box::new(build_status_ctx(state, ctx, store))),
            };
        }
        if !outcome.notices.is_empty() {
            let msg = format!(
                "Deleted history entry {id} and its files. {}",
                outcome.notices.join(" ")
            );
            ctx.hub.broadcast(&DaemonEvent::Notice {
                message: msg.clone(),
            });
            return Response::Ok {
                message: Some(msg),
                state: Some(Box::new(build_status_ctx(state, ctx, store))),
            };
        }
        Response::Ok {
            message: Some(if delete_files {
                format!("deleted history entry {id} and its files")
            } else {
                format!("removed history entry {id} from list")
            }),
            state: Some(Box::new(build_status_ctx(state, ctx, store))),
        }
    } else {
        Response::Error {
            error: format!("history entry {id} not found"),
        }
    }
}

pub(super) fn handle_toggle_star(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    id: u64,
    state: DictationState,
) -> Response {
    if let Some(entry) = ctx.history.iter_mut().find(|e| e.id == id) {
        entry.starred = !entry.starred;
        if ctx.cfg.archive.persist_history {
            let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
        }
        ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
            history: wire_history(ctx.history),
        });
        Response::Ok {
            message: Some(format!("toggled star on {id}")),
            state: Some(Box::new(build_status_ctx(state, ctx, store))),
        }
    } else {
        Response::Error {
            error: format!("history entry {id} not found"),
        }
    }
}

pub(super) fn handle_clear_history(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    state: DictationState,
) -> Response {
    ctx.history.retain(|e| e.starred);
    if ctx.cfg.archive.persist_history {
        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
    }
    if ctx.history.is_empty() {
        ctx.hub.broadcast(&DaemonEvent::HistoryCleared);
    } else {
        ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
            history: wire_history(ctx.history),
        });
    }
    Response::Ok {
        message: Some("cleared unstarred history".to_string()),
        state: Some(Box::new(build_status_ctx(state, ctx, store))),
    }
}

pub(super) fn handle_add_language(
    ctx: &mut DaemonCtx<'_>,
    store: &mut ModelStore,
    raw_code: &str,
) -> Response {
    let code = raw_code.trim().to_ascii_lowercase();
    if code.is_empty() {
        return Response::Error {
            error: "language code cannot be empty".to_string(),
        };
    }

    if ctx
        .router
        .active_languages()
        .iter()
        .any(|l| l.eq_ignore_ascii_case(&code))
    {
        return Response::Ok {
            message: Some(format!("language '{code}' is already active")),
            state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
        };
    }

    let pack_name = match pack_for_lang(&code, &ctx.cfg.languages.pack_overrides) {
        Ok(p) => p,
        Err(error) => return Response::Error { error },
    };

    let models_dir = ctx.cfg.models_dir();
    let pack_exists = models_dir.join(&pack_name).exists();
    let lid_exists = models_dir.join(LID_FILE).exists();

    if pack_exists && lid_exists {
        match store.ensure_language_loaded(&code) {
            Ok(loaded_code) => {
                let was_single = ctx.router.active_languages().len() == 1;
                ctx.router.add_language(&loaded_code, was_single);
                persist_languages(ctx.cfg, ctx.config_path, ctx.router);
                broadcast_languages_changed(ctx.cfg, store, ctx.router, ctx.hub);
                Response::Ok {
                    message: Some(format!("added language '{loaded_code}'")),
                    state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
                }
            }
            Err(error) => Response::Error { error },
        }
    } else {
        // Key in-flight downloads by PACK filename so two languages sharing a pack
        // cannot race on the same temp file.
        if !ctx.in_flight_downloads.insert(pack_name.clone()) {
            return Response::Ok {
                message: Some(format!("already downloading {pack_name}")),
                state: None,
            };
        }

        let dl_code = code.clone();
        let dl_pack = pack_name.clone();
        let dl_hub = ctx.hub.clone();
        let dl_tx = ctx.msg_tx.clone();
        let need_lid = !lid_exists;

        dl_hub.broadcast(&DaemonEvent::ModelDownloadProgress {
            code: dl_code.clone(),
            pack: dl_pack.clone(),
            percent: 0,
            done: false,
            error: None,
        });

        thread::Builder::new()
            .name(format!("dl-{dl_code}"))
            .spawn(move || {
                let res = (|| -> Result<(), String> {
                    if need_lid {
                        download_file_with_progress(&models_dir, LID_FILE, |_| {})?;
                    }
                    download_file_with_progress(&models_dir, &dl_pack, |pct| {
                        dl_hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                            code: dl_code.clone(),
                            pack: dl_pack.clone(),
                            percent: pct,
                            done: false,
                            error: None,
                        });
                    })?;
                    Ok(())
                })();

                let _ = dl_tx.send(DaemonMsg::PackDownloaded {
                    code: dl_code,
                    pack: dl_pack,
                    result: res,
                });
            })
            .ok();

        Response::Ok {
            message: Some(format!("downloading {pack_name} for '{code}'...")),
            state: None,
        }
    }
}

pub(super) fn finish_language_download(
    ctx: &mut DaemonCtx<'_>,
    store: &mut ModelStore,
    code: &str,
    pack: &str,
    result: Result<(), String>,
) {
    match result.and_then(|()| store.ensure_language_loaded(code)) {
        Ok(loaded_code) => {
            let was_single = ctx.router.active_languages().len() == 1;
            ctx.router.add_language(&loaded_code, was_single);
            persist_languages(ctx.cfg, ctx.config_path, ctx.router);
            ctx.hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                code: loaded_code,
                pack: pack.to_string(),
                percent: 100,
                done: true,
                error: None,
            });
            broadcast_languages_changed(ctx.cfg, store, ctx.router, ctx.hub);
        }
        Err(err) => {
            eprintln!("[daemon] failed adding language '{code}': {err}");
            ctx.hub.broadcast(&DaemonEvent::ModelDownloadProgress {
                code: code.to_string(),
                pack: pack.to_string(),
                percent: 0,
                done: true,
                error: Some(err.clone()),
            });
            ctx.hub.broadcast(&DaemonEvent::Error { message: err });
        }
    }
}

pub(super) fn handle_remove_language(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    code: &str,
) -> Response {
    match ctx.router.remove_language(code) {
        Ok(()) => {
            persist_languages(ctx.cfg, ctx.config_path, ctx.router);
            broadcast_languages_changed(ctx.cfg, store, ctx.router, ctx.hub);
            Response::Ok {
                message: Some(format!("removed language '{code}'")),
                state: Some(Box::new(build_status_ctx(DictationState::Idle, ctx, store))),
            }
        }
        Err(error) => Response::Error { error },
    }
}

pub(super) fn handle_set_lang(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    mode: &str,
    state: DictationState,
) -> Response {
    match ctx.router.set_mode(mode) {
        Ok(new_mode) => {
            eprintln!("[daemon] language mode -> {new_mode}");
            persist_languages(ctx.cfg, ctx.config_path, ctx.router);
            ctx.hub.broadcast(&DaemonEvent::LanguageModeChanged {
                mode: new_mode.clone(),
            });
            Response::Ok {
                message: Some(format!("language mode set to {new_mode}")),
                state: Some(Box::new(build_status_ctx(state, ctx, store))),
            }
        }
        Err(error) => Response::Error { error },
    }
}

pub(super) fn handle_cycle_lang(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    state: DictationState,
) -> Response {
    let new_mode = ctx.router.cycle_mode();
    eprintln!("[daemon] language mode -> {new_mode}");
    persist_languages(ctx.cfg, ctx.config_path, ctx.router);
    ctx.hub.broadcast(&DaemonEvent::LanguageModeChanged {
        mode: new_mode.clone(),
    });
    Response::Ok {
        message: Some(format!("language mode set to {new_mode}")),
        state: Some(Box::new(build_status_ctx(state, ctx, store))),
    }
}

pub(super) fn handle_set_output(
    ctx: &mut DaemonCtx<'_>,
    store: &ModelStore,
    mode: &str,
    state: DictationState,
) -> Response {
    match ctx.output.set_preset(mode) {
        Ok(preset) => {
            ctx.cfg.output.mode = match preset.as_str() {
                "paste" => {
                    ctx.cfg.output.paste_shortcut = "ctrl+v".to_string();
                    "paste".to_string()
                }
                "paste_terminal" => {
                    ctx.cfg.output.paste_shortcut = "ctrl+shift+v".to_string();
                    "paste".to_string()
                }
                "shift+insert" => {
                    ctx.cfg.output.paste_shortcut = "shift+insert".to_string();
                    "paste".to_string()
                }
                other => other.to_string(),
            };
            let _ = ctx.cfg.save(ctx.config_path);
            let label = ctx.output.mode_label();
            eprintln!("[daemon] output preset -> {preset} ({label})");
            ctx.hub.broadcast(&DaemonEvent::OutputModeChanged {
                output_mode: label,
                output_preset: preset.clone(),
            });
            Response::Ok {
                message: Some(format!("output mode set to {preset}")),
                state: Some(Box::new(build_status_ctx(state, ctx, store))),
            }
        }
        Err(error) => Response::Error { error },
    }
}

fn persist_languages(cfg: &mut Config, config_path: Option<&Path>, router: &LanguageRouter) {
    cfg.languages.mode = router.mode().to_string();
    cfg.languages.active = router.active_languages().to_vec();
    if let Err(e) = cfg.save(config_path) {
        eprintln!("[daemon] warning: could not save config: {e}");
    }
}

fn broadcast_languages_changed(
    cfg: &Config,
    store: &ModelStore,
    router: &LanguageRouter,
    hub: &SubscriberHub,
) {
    hub.broadcast(&DaemonEvent::LanguagesChanged {
        mode: router.mode().to_string(),
        active_languages: router.active_languages().to_vec(),
        loaded_languages: store.loaded_languages().to_vec(),
        lid_enabled: store.lid_enabled(),
        catalog: build_catalog(cfg, router),
    });
}

pub(super) fn build_catalog(cfg: &Config, router: &LanguageRouter) -> Vec<CatalogEntry> {
    let models_dir = cfg.models_dir();
    let active = router.active_languages();
    LANG_CATALOG
        .iter()
        .map(|m| {
            let pack = pack_for_lang(m.code, &cfg.languages.pack_overrides)
                .unwrap_or_else(|_| m.pack.to_string());
            let downloaded = models_dir.join(&pack).exists();
            let is_active = active.iter().any(|l| l.eq_ignore_ascii_case(m.code));
            let url = Some(tiny_dictate_core::models::hf_gz_url(&pack));
            let sha256 = tiny_dictate_core::models::pinned_sha256(&pack).map(str::to_string);
            CatalogEntry {
                code: m.code.to_string(),
                name: m.name.to_string(),
                native: m.native.to_string(),
                pack,
                downloaded,
                active: is_active,
                url,
                sha256,
            }
        })
        .collect()
}

pub(super) fn build_settings_ctx(ctx: &DaemonCtx<'_>) -> DaemonSettings {
    build_settings(
        ctx.cfg,
        ctx.speaker_model.as_ref(),
        ctx.voices,
        ctx.portal.as_ref(),
    )
}

pub(super) fn build_settings(
    cfg: &Config,
    speaker_model: Option<&SpeakerModel>,
    voices: &[VoiceProfile],
    portal: Option<&PortalShortcuts>,
) -> DaemonSettings {
    let ps = portal.map(|p| p.status()).unwrap_or_default();
    let speaker_downloaded = cfg.models_dir().join(SPEAKER_MODEL_FILE).exists();
    DaemonSettings {
        archive_enabled: cfg.archive.enabled,
        archive_dir: cfg.archive_dir().to_string_lossy().into_owned(),
        archive_layout: cfg.archive.layout.clone(),
        archive_min_chars: cfg.archive.min_chars,
        persist_history: cfg.archive.persist_history,
        chimes_enabled: cfg.audio.chimes_enabled,
        chimes_volume: cfg.audio.chimes_volume,
        portal_shortcuts_enabled: cfg.shortcuts.portal_enabled,
        portal_shortcuts_active: ps.active,
        portal_shortcuts_error: ps.error,
        restore_clipboard: cfg.output.restore_clipboard,
        auto_stop_on_eou: cfg.engine.auto_stop_on_eou,
        trailing_space: cfg.pipeline.trailing_space,
        audio_source: cfg.audio.source.clone(),
        diarization_enabled: cfg.diarization.enabled,
        meeting_mode: cfg.diarization.meeting_mode,
        speaker_threshold: cfg.diarization.similarity_threshold,
        speaker_model_downloaded: speaker_downloaded,
        speaker_model_loaded: speaker_model.is_some(),
        owner_voice: cfg.diarization.owner_voice.clone(),
        auto_adapt_owner: cfg.diarization.auto_adapt_owner,
        ai_prompt_template: cfg.ai.prompt_template.clone(),
        ai_cleanup_command: cfg.ai.cleanup_command.clone().unwrap_or_default(),
        ai_helper_path: ai::detect_local_cleanup_helper(),
        vision_model: cfg.ai.vision_model.clone(),
        auto_analyze_live: cfg.ai.auto_analyze_live,
        enrolled_voices: voices.iter().map(VoiceProfile::info).collect(),
        context_phrases: cfg.engine.context_phrases.clone(),
        history_limit: cfg.general.history_limit,
        meeting_max_secs: cfg.diarization.meeting_max_secs,
    }
}

pub(super) fn build_status_ctx(
    state: DictationState,
    ctx: &DaemonCtx<'_>,
    store: &ModelStore,
) -> DaemonStatus {
    build_status(
        state,
        ctx.cfg,
        store,
        ctx.router,
        ctx.output,
        ctx.speaker_model.as_ref(),
        ctx.voices,
        ctx.portal.as_ref(),
        ctx.history,
        ctx.startup_warning.clone(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_status(
    state: DictationState,
    cfg: &Config,
    store: &ModelStore,
    router: &LanguageRouter,
    output: &OutputDispatcher,
    speaker_model: Option<&SpeakerModel>,
    voices: &[VoiceProfile],
    portal: Option<&PortalShortcuts>,
    history: &VecDeque<HistoryEntry>,
    startup_warning: Option<String>,
) -> DaemonStatus {
    DaemonStatus {
        protocol: PROTOCOL_VERSION,
        state,
        language_mode: router.mode().to_string(),
        active_languages: router.active_languages().to_vec(),
        loaded_languages: store.loaded_languages().to_vec(),
        last_detected_lang: router.last_detected_lang().map(str::to_string),
        lid_enabled: store.lid_enabled(),
        output_mode: output.mode_label(),
        output_preset: output.preset_name().to_string(),
        settings: build_settings(cfg, speaker_model, voices, portal),
        history: wire_history(history),
        catalog: build_catalog(cfg, router),
        startup_warning,
        live_attachments: Vec::new(),
        live_attachments_dir: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn delete_history_keeps_files_when_delete_files_false_and_deletes_all_when_true() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-del-hist-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let archive_dir = tmp_root.join("archive");
        fs::create_dir_all(&archive_dir).unwrap();

        let make_meeting = |stem: &str, id: u64| {
            let md = archive_dir.join(format!("{stem}.md"));
            let att_dir = archive_dir.join(format!("{stem}_attachments"));
            let ai_md = archive_dir.join(format!("{stem}_cleaned_gemma.md"));
            fs::write(&md, "# Meeting\n\nBody.\n").unwrap();
            fs::create_dir_all(&att_dir).unwrap();
            fs::write(att_dir.join("attachment-001.png"), b"png").unwrap();
            fs::write(&ai_md, "Cleaned.\n").unwrap();
            let entry = HistoryEntry {
                id,
                entry_uid: Some(archive::generate_entry_uid()),
                timestamp_ms: 1_700_000_000_000 + id,
                lang: "fi".to_string(),
                confidence: None,
                text: "Body.".to_string(),
                duration_secs: 12.0,
                decode_ms: 100,
                starred: false,
                archive_file: Some(md.to_string_lossy().into_owned()),
                speaker_embeddings: BTreeMap::new(),
                learnable_speakers: Vec::new(),
                attachments_dir: Some(att_dir.to_string_lossy().into_owned()),
                attachments: Vec::new(),
                last_ai_attachments_fingerprint: None,
            };
            (entry, md, att_dir, ai_md)
        };

        let (e1, md1, att1, ai1) = make_meeting("2026-12-31_10-00-00_meeting", 1);
        let (e2, md2, att2, ai2) = make_meeting("2026-12-31_11-00-00_meeting", 2);
        let mut hist = VecDeque::from([e1, e2]);

        // 1. "Remove from list" (delete_files = false): entry removed, ALL files kept!
        let out1 = remove_history_entry_and_optional_files(&mut hist, 1, &archive_dir, false)
            .expect("entry 1 found");
        assert!(out1.errors.is_empty() && out1.notices.is_empty());
        assert_eq!(hist.len(), 1);
        assert!(md1.exists(), "transcript must remain when delete_files=false");
        assert!(att1.exists(), "attachments dir must remain when delete_files=false");
        assert!(ai1.exists(), "AI cleaned file must remain when delete_files=false");

        // 2. "Delete files too" (delete_files = true): entry + transcript + attachments + AI files removed!
        let out2 = remove_history_entry_and_optional_files(&mut hist, 2, &archive_dir, true)
            .expect("entry 2 found");
        assert!(out2.errors.is_empty() && out2.notices.is_empty());
        assert!(hist.is_empty());
        assert!(!md2.exists(), "transcript must be deleted when delete_files=true");
        assert!(!att2.exists(), "attachments dir must be deleted when delete_files=true");
        assert!(!ai2.exists(), "AI cleaned file must be deleted when delete_files=true");

        // 3. Daily layout: "Delete files too" removes only that entry's section + its UID-scoped AI copies,
        // keeps another same-day entry's AI copies, preserves older UID-less AI copies with a notice,
        // and still deletes AI copies while keeping the error if the daily marker is missing.
        let daily_md = archive_dir.join("2026-12-31.md");
        let daily_str = daily_md.to_str().unwrap();
        let daily_before = "# Dictations — 2026-12-31\n\n\
            ## 09:00:00 [FI]\n<!-- tiny-dictate-entry:daily-uid-1 -->\n\nFirst daily note.\n\n\
            ## 09:05:00 [EN]\n<!-- tiny-dictate-entry:daily-uid-2 -->\n\nSecond daily note.\n## Embedded heading\nStill second.\n\n";
        fs::write(&daily_md, daily_before).unwrap();
        let ai_d1 = archive::save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            9,
            Some("daily-uid-1"),
            "gemma",
            "Cleaned 1",
        )
        .unwrap();
        let ai_d2 = archive::save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            10,
            Some("daily-uid-2"),
            "compare",
            "Compare 2",
        )
        .unwrap();
        let ai_missing = archive::save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            11,
            Some("missing-uid"),
            "gemma",
            "Cleaned missing",
        )
        .unwrap();
        let legacy_ai = archive_dir.join("2026-12-31_compare.md");
        fs::write(&legacy_ai, "Old pre-UID compare file.\n").unwrap();

        let make_daily_entry = |id: u64, uid: &str, text: &str| HistoryEntry {
            id,
            entry_uid: Some(uid.to_string()),
            timestamp_ms: 1_700_000_000_000 + id,
            lang: "fi".to_string(),
            confidence: None,
            text: text.to_string(),
            duration_secs: 3.0,
            decode_ms: 40,
            starred: false,
            archive_file: Some(daily_md.to_string_lossy().into_owned()),
            speaker_embeddings: BTreeMap::new(),
            learnable_speakers: Vec::new(),
            attachments_dir: None,
            attachments: Vec::new(),
            last_ai_attachments_fingerprint: None,
        };
        let mut daily_hist = VecDeque::from([
            make_daily_entry(10, "daily-uid-2", "Second daily note.\n## Embedded heading\nStill second."),
            make_daily_entry(11, "missing-uid", "Missing marker entry."),
        ]);
        let out_daily =
            remove_history_entry_and_optional_files(&mut daily_hist, 10, &archive_dir, true)
                .expect("entry 10 found");
        assert!(out_daily.errors.is_empty(), "unexpected daily delete errors: {:?}", out_daily.errors);
        assert_eq!(out_daily.notices.len(), 1);
        assert!(out_daily.notices[0].starts_with("Older AI copies"));
        assert!(!ai_d2.exists(), "deleted daily entry's _compare copy must be removed");
        assert!(ai_d1.exists(), "other same-day entry's AI copy must remain");
        assert!(legacy_ai.exists(), "older UID-less AI copy must never be deleted");
        let after_del = fs::read_to_string(&daily_md).unwrap();
        assert_eq!(
            after_del,
            "# Dictations — 2026-12-31\n\n## 09:00:00 [FI]\n<!-- tiny-dictate-entry:daily-uid-1 -->\n\nFirst daily note.\n\n"
        );

        let out_missing =
            remove_history_entry_and_optional_files(&mut daily_hist, 11, &archive_dir, true)
                .expect("entry 11 found");
        assert!(!ai_missing.exists(), "entry's own AI copy must still be removed even if daily marker is missing");
        assert_eq!(out_missing.errors.len(), 1);
        assert!(out_missing.errors[0].contains("still in the daily file"));
        assert_eq!(out_missing.notices.len(), 1);
        assert_eq!(fs::read_to_string(&daily_md).unwrap(), after_del);

        // 4. Autosave off (archive_file = None): deletes UID-scoped AI copies, keeps others and legacy copies with notice.
        let unarch_ai_1 = archive::save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            20,
            Some("unarch-uid-1"),
            "gemma",
            "Unarchived 1",
        )
        .unwrap();
        let unarch_ai_2 = archive::save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            21,
            Some("unarch-uid-10"),
            "compare",
            "Unarchived 2",
        )
        .unwrap();
        let legacy_unarch = archive_dir.join("2026-12-31_12-00-00_20_cleaned.md");
        fs::write(&legacy_unarch, "Older unarchived AI copy.\n").unwrap();
        let mut unarch_hist = VecDeque::from([HistoryEntry {
            id: 20,
            entry_uid: Some("unarch-uid-1".to_string()),
            timestamp_ms: 1_700_000_000_020,
            lang: "fi".to_string(),
            confidence: None,
            text: "No archive file.".to_string(),
            duration_secs: 2.0,
            decode_ms: 30,
            starred: false,
            archive_file: None,
            speaker_embeddings: BTreeMap::new(),
            learnable_speakers: Vec::new(),
            attachments_dir: None,
            attachments: Vec::new(),
            last_ai_attachments_fingerprint: None,
        }]);
        let out_unarch =
            remove_history_entry_and_optional_files(&mut unarch_hist, 20, &archive_dir, true)
                .expect("entry 20 found");
        assert!(out_unarch.errors.is_empty());
        assert_eq!(out_unarch.notices.len(), 1);
        assert!(out_unarch.notices[0].starts_with("Older AI copies"));
        assert!(!unarch_ai_1.exists(), "unarchived entry's own AI copy must be deleted");
        assert!(unarch_ai_2.exists(), "other unarchived entry's AI copy must remain");
        assert!(legacy_unarch.exists(), "older UID-less unarchived AI copy must remain");

        let _ = fs::remove_dir_all(&tmp_root);
    }
}
