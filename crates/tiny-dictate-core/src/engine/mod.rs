pub mod router;

use crate::config::Config;
use crate::engine::router::{DecisionSource, LangDecision, LanguageRouter};
use crate::models::{LID_FILE, PARA_FILE, VAD_FILE, pack_for_lang};
use std::collections::HashMap;
use std::fs;
use std::time::Instant;

/// Incremental update returned after feeding a chunk of microphone PCM into an active utterance.
#[derive(Debug, Default)]
pub struct UtteranceStep {
    /// Emitted once when language is locked in (either immediately in pinned mode or via early `tinylid`).
    pub lang_detected: Option<LangDecision>,
    /// Newly finalized words emitted by TinyASR on this chunk (with start/end timestamps for speaker diarization).
    pub newly_committed: Vec<tinyasr::Word>,
    /// Latest live transcript snapshot when updated.
    pub partial: Option<PartialSnapshot>,
    /// True if TinyASR's end-of-turn head predicts the user finished speaking and `auto_stop` is enabled.
    pub should_auto_stop: bool,
}

#[derive(Debug, Clone)]
pub struct PartialSnapshot {
    pub lang: String,
    pub committed: String,
    pub open: String,
    pub tail: String,
}

#[derive(Debug, Clone)]
pub struct FinalTranscript {
    pub lang: String,
    pub confidence: Option<f32>,
    pub text: String,
    pub duration_secs: f32,
    pub decode_ms: u64,
}

/// Immutable store of pre-loaded TinyASR `.tzf` packs and `tinylid`.
/// Kept separate from mutable `LanguageRouter` so live `Session<'_>` lifetimes remain clean.
pub struct ModelStore {
    packs: Vec<tinyasr::Models>,
    pack_cache: HashMap<String, usize>,
    /// Maps lowercased language code -> (pack index, canonical model language code).
    lang_index: HashMap<String, (usize, String)>,
    loaded_langs: Vec<String>,
    lid: Option<tinyasr::lid::Model>,
    models_dir: std::path::PathBuf,
    pack_overrides: std::collections::BTreeMap<String, String>,
    threads: usize,
    use_tinypar: bool,
    beam: usize,
    low_cpu: bool,
    auto_stop_on_eou: bool,
    eou_threshold: f32,
    context_phrases: Vec<String>,
    context_score: f32,
}

impl ModelStore {
    pub fn load(cfg: &Config) -> Result<Self, String> {
        let models_dir = cfg.models_dir();
        let vad_path = models_dir.join(VAD_FILE);
        if !vad_path.exists() {
            return Err(format!(
                "missing Silero VAD model at {}. Run `tiny-dictate models download` first.",
                vad_path.display()
            ));
        }
        let para_path = models_dir.join(PARA_FILE);
        let use_para = cfg.engine.use_tinypar && para_path.exists();
        let threads = cfg.effective_threads();

        let mut packs: Vec<tinyasr::Models> = Vec::new();
        let mut pack_cache: HashMap<String, usize> = HashMap::new();
        let mut lang_index: HashMap<String, (usize, String)> = HashMap::new();
        let mut loaded_langs: Vec<String> = Vec::new();

        for lang in &cfg.languages.active {
            let pack_name = pack_for_lang(lang, &cfg.languages.pack_overrides)?;
            let pack_idx = if let Some(&idx) = pack_cache.get(&pack_name) {
                idx
            } else {
                let pack_path = models_dir.join(&pack_name);
                if !pack_path.exists() {
                    return Err(format!(
                        "missing model pack {} for language '{}'. Run `tiny-dictate models download` first.",
                        pack_path.display(),
                        lang
                    ));
                }
                let t0 = Instant::now();
                let mut models = tinyasr::Models::load_file(&pack_path, &vad_path)
                    .map_err(|e| format!("failed to load {}: {e}", pack_path.display()))?;
                models.set_threads(threads);
                if use_para {
                    models
                        .set_para_file(Some(&para_path))
                        .map_err(|e| format!("failed to load {}: {e}", para_path.display()))?;
                }
                eprintln!(
                    "[engine] loaded {} (langs: {:?}, threads: {}) in {} ms",
                    pack_name,
                    models.langs(),
                    threads,
                    t0.elapsed().as_millis()
                );
                let idx = packs.len();
                packs.push(models);
                pack_cache.insert(pack_name, idx);
                idx
            };

            let canonical = packs[pack_idx]
                .langs()
                .iter()
                .find(|c| {
                    c.eq_ignore_ascii_case(lang)
                        || c.split(['-', '_'])
                            .next()
                            .is_some_and(|b| b.eq_ignore_ascii_case(lang))
                })
                .map(|s| (*s).to_string())
                .ok_or_else(|| {
                    format!(
                        "pack for '{}' does not contain it (pack languages: {:?})",
                        lang,
                        packs[pack_idx].langs()
                    )
                })?;

            lang_index.insert(lang.to_ascii_lowercase(), (pack_idx, canonical.clone()));
            lang_index.insert(canonical.to_ascii_lowercase(), (pack_idx, canonical));
            loaded_langs.push(lang.clone());
        }

        if loaded_langs.is_empty() {
            return Err("no active languages configured in [languages.active]".to_string());
        }

        let lid_path = models_dir.join(LID_FILE);
        let lid = if lid_path.exists() {
            let t0 = Instant::now();
            let mut lid_model = tinyasr::lid::Model::from_file(&lid_path)
                .map_err(|e| format!("failed to load {}: {e}", lid_path.display()))?;
            let vad_bytes = fs::read(&vad_path)
                .map_err(|e| format!("failed to read {}: {e}", vad_path.display()))?;
            lid_model
                .set_vad(&vad_bytes)
                .map_err(|e| format!("failed to bind VAD to tinylid: {e}"))?;
            lid_model.set_threads(threads);
            eprintln!(
                "[engine] loaded {} ({} languages, VAD gated) in {} ms",
                LID_FILE,
                lid_model.languages().len(),
                t0.elapsed().as_millis()
            );
            Some(lid_model)
        } else {
            if loaded_langs.len() > 1 && cfg.languages.mode.eq_ignore_ascii_case("auto") {
                eprintln!(
                    "[engine] warning: {} not found; dual-language auto detection disabled until downloaded",
                    lid_path.display()
                );
            }
            None
        };

        Ok(Self {
            packs,
            pack_cache,
            lang_index,
            loaded_langs,
            lid,
            models_dir,
            pack_overrides: cfg.languages.pack_overrides.clone(),
            threads,
            use_tinypar: cfg.engine.use_tinypar,
            beam: cfg.engine.beam.max(1),
            low_cpu: cfg.engine.low_cpu,
            auto_stop_on_eou: cfg.engine.auto_stop_on_eou,
            eou_threshold: cfg.engine.eou_threshold.clamp(0.1, 0.99),
            context_phrases: cfg.engine.context_phrases.clone(),
            context_score: cfg.engine.context_score,
        })
    }

    /// Hot-loads a language (and its `.tzf` pack if not already in RAM, plus `tinylid` if now present).
    /// Must only be called when no live `Utterance` borrows `self`.
    pub fn ensure_language_loaded(&mut self, lang: &str) -> Result<String, String> {
        let lower = lang.trim().to_ascii_lowercase();
        if self.lang_index.contains_key(&lower) {
            if !self
                .loaded_langs
                .iter()
                .any(|l| l.eq_ignore_ascii_case(&lower))
            {
                self.loaded_langs.push(lower.clone());
            }
            self.ensure_lid_loaded()?;
            return Ok(lower);
        }

        let pack_name = pack_for_lang(&lower, &self.pack_overrides)?;
        let vad_path = self.models_dir.join(VAD_FILE);
        let para_path = self.models_dir.join(PARA_FILE);
        let use_para = self.use_tinypar && para_path.exists();

        let pack_idx = if let Some(&idx) = self.pack_cache.get(&pack_name) {
            idx
        } else {
            let pack_path = self.models_dir.join(&pack_name);
            if !pack_path.exists() {
                return Err(format!(
                    "model pack {} is not downloaded yet",
                    pack_path.display()
                ));
            }
            let t0 = Instant::now();
            let mut models = tinyasr::Models::load_file(&pack_path, &vad_path)
                .map_err(|e| format!("failed to load {}: {e}", pack_path.display()))?;
            models.set_threads(self.threads);
            if use_para {
                models
                    .set_para_file(Some(&para_path))
                    .map_err(|e| format!("failed to load {}: {e}", para_path.display()))?;
            }
            eprintln!(
                "[engine] hot-loaded {} (langs: {:?}, threads: {}) in {} ms",
                pack_name,
                models.langs(),
                self.threads,
                t0.elapsed().as_millis()
            );
            let idx = self.packs.len();
            self.packs.push(models);
            self.pack_cache.insert(pack_name, idx);
            idx
        };

        let canonical = self.packs[pack_idx]
            .langs()
            .iter()
            .find(|c| {
                c.eq_ignore_ascii_case(&lower)
                    || c.split(['-', '_'])
                        .next()
                        .is_some_and(|b| b.eq_ignore_ascii_case(&lower))
            })
            .map(|s| (*s).to_string())
            .ok_or_else(|| {
                format!(
                    "pack for '{}' does not contain it (pack languages: {:?})",
                    lower,
                    self.packs[pack_idx].langs()
                )
            })?;

        self.lang_index
            .insert(lower.clone(), (pack_idx, canonical.clone()));
        self.lang_index
            .insert(canonical.to_ascii_lowercase(), (pack_idx, canonical));
        if !self
            .loaded_langs
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&lower))
        {
            self.loaded_langs.push(lower.clone());
        }
        self.ensure_lid_loaded()?;
        Ok(lower)
    }

    fn ensure_lid_loaded(&mut self) -> Result<(), String> {
        if self.lid.is_some() {
            return Ok(());
        }
        let lid_path = self.models_dir.join(LID_FILE);
        if !lid_path.exists() {
            return Ok(());
        }
        let vad_path = self.models_dir.join(VAD_FILE);
        let t0 = Instant::now();
        let mut lid_model = tinyasr::lid::Model::from_file(&lid_path)
            .map_err(|e| format!("failed to load {}: {e}", lid_path.display()))?;
        let vad_bytes = fs::read(&vad_path)
            .map_err(|e| format!("failed to read {}: {e}", vad_path.display()))?;
        lid_model
            .set_vad(&vad_bytes)
            .map_err(|e| format!("failed to bind VAD to tinylid: {e}"))?;
        lid_model.set_threads(self.threads);
        eprintln!(
            "[engine] hot-loaded {} ({} languages, VAD gated) in {} ms",
            LID_FILE,
            lid_model.languages().len(),
            t0.elapsed().as_millis()
        );
        self.lid = Some(lid_model);
        Ok(())
    }

    pub fn loaded_languages(&self) -> &[String] {
        &self.loaded_langs
    }

    pub fn lid(&self) -> Option<&tinyasr::lid::Model> {
        self.lid.as_ref()
    }

    pub fn lid_enabled(&self) -> bool {
        self.lid.is_some()
    }

    pub fn set_context_phrases(&mut self, phrases: Vec<String>) {
        self.context_phrases = phrases;
    }

    pub fn set_auto_stop_on_eou(&mut self, enabled: bool) {
        self.auto_stop_on_eou = enabled;
    }

    fn lookup_pack(&self, lang: &str) -> Result<(&tinyasr::Models, &str), String> {
        let key = lang.trim().to_ascii_lowercase();
        let &(pack_idx, ref canonical) = self
            .lang_index
            .get(&key)
            .ok_or_else(|| format!("language '{lang}' is not loaded"))?;
        Ok((&self.packs[pack_idx], canonical.as_str()))
    }

    pub fn create_session(&self, lang: &str) -> Result<tinyasr::Session<'_>, String> {
        let (models, canonical) = self.lookup_pack(lang)?;
        let start = Instant::now();
        let opts = tinyasr::Options {
            clock: Some(Box::new(move || start.elapsed().as_secs_f64())),
            decode_rtf: 0.05,
            beam: self.beam,
            low_cpu: self.low_cpu,
        };
        let mut session = tinyasr::Session::new(models, canonical, opts)?;
        if !self.context_phrases.is_empty() {
            let refs: Vec<&str> = self.context_phrases.iter().map(String::as_str).collect();
            session.set_context_phrases(&refs, self.context_score);
        }
        Ok(session)
    }

    pub fn decode_full_context(&self, lang: &str, pcm: &[f32]) -> Result<String, String> {
        let (models, canonical) = self.lookup_pack(lang)?;
        let mut tx = tinyasr::Transcription::new(models, canonical, self.beam)?;
        if !self.context_phrases.is_empty() {
            let refs: Vec<&str> = self.context_phrases.iter().map(String::as_str).collect();
            tx.set_context_phrases(&refs, self.context_score);
        }
        tx.push(pcm);
        tx.finish();
        let mut all_words = Vec::new();
        for piece in tx {
            all_words.extend(piece);
        }
        Ok(join_words(&all_words))
    }

    /// One-shot offline transcription of a complete 16 kHz mono f32 buffer.
    pub fn transcribe_pcm(
        &self,
        router: &mut LanguageRouter,
        pcm: &[f32],
        lang_override: Option<&str>,
    ) -> Result<FinalTranscript, String> {
        let t0 = Instant::now();
        let effective = router.effective_mode(lang_override)?.to_string();
        let decision = router.resolve_final(&effective, self.lid(), pcm);
        let text = self.decode_full_context(&decision.lang, pcm)?;
        Ok(FinalTranscript {
            lang: decision.lang,
            confidence: decision.confidence,
            text,
            duration_secs: pcm.len() as f32 / tinyasr::SAMPLE_RATE as f32,
            decode_ms: t0.elapsed().as_millis() as u64,
        })
    }

    /// Starts a live streaming + dual-language utterance.
    pub fn begin_utterance<'m>(
        &'m self,
        router: &LanguageRouter,
        lang_override: Option<&str>,
        auto_stop_override: Option<bool>,
    ) -> Result<Utterance<'m>, String> {
        let effective_mode = router.effective_mode(lang_override)?.to_string();
        let auto_stop = auto_stop_override.unwrap_or(self.auto_stop_on_eou);
        Ok(Utterance {
            store: self,
            effective_mode,
            auto_stop,
            pcm: Vec::with_capacity(tinyasr::SAMPLE_RATE as usize * 8),
            pcm_base_sample: 0,
            total_samples: 0,
            session_start_sample: 0,
            vad_scanned_abs: 0,
            pre_lock_first_speech_abs: None,
            pre_lock_speech_samples: 0,
            last_lid_check_abs: 0,
            locked_lang: None,
            session: None,
            committed_words: Vec::new(),
            committed_text_cache: String::new(),
            open_words: Vec::new(),
            tail_words: Vec::new(),
        })
    }
}

/// Returned by [`Utterance::finish_for_meeting`] with the trailing PCM window and its exact
/// absolute base offset so the final turn is always diarized against the exact right audio slice.
pub struct MeetingFinish {
    pub transcript: FinalTranscript,
    pub trailing_words: Vec<tinyasr::Word>,
    pub decision: Option<LangDecision>,
    pcm_window: Vec<f32>,
    pcm_base_sample: usize,
}

impl MeetingFinish {
    /// Slices audio between `[start_secs, end_secs]` on the global utterance timeline.
    /// Returns `&[]` if outside the retained window (never silently falls back to the whole buffer).
    pub fn pcm_slice(&self, start_secs: f32, end_secs: f32) -> &[f32] {
        let sr = tinyasr::SAMPLE_RATE as f32;
        let s_abs = (start_secs.max(0.0) * sr) as usize;
        let e_abs = (end_secs.max(start_secs) * sr) as usize;
        if e_abs <= self.pcm_base_sample {
            return &[];
        }
        let s_rel = s_abs.saturating_sub(self.pcm_base_sample).min(self.pcm_window.len());
        let e_rel = e_abs.saturating_sub(self.pcm_base_sample).min(self.pcm_window.len());
        &self.pcm_window[s_rel..e_rel.max(s_rel)]
    }
}

/// Active live dictation utterance borrowing immutable `ModelStore`.
pub struct Utterance<'m> {
    store: &'m ModelStore,
    effective_mode: String,
    auto_stop: bool,
    pcm: Vec<f32>,
    pcm_base_sample: usize,
    total_samples: usize,
    /// Absolute sample index at which `session` started (added to TinyASR word timestamps).
    session_start_sample: usize,
    /// Absolute sample index up to which incremental pre-lock VAD has scanned.
    vad_scanned_abs: usize,
    /// Absolute sample index where speech was first detected before lock (never trim past this!).
    pre_lock_first_speech_abs: Option<usize>,
    /// Accumulated VAD speech samples before language lock.
    pre_lock_speech_samples: usize,
    /// Absolute sample index of last LID check (~300 ms cadence).
    last_lid_check_abs: usize,
    locked_lang: Option<String>,
    session: Option<tinyasr::Session<'m>>,
    committed_words: Vec<tinyasr::Word>,
    committed_text_cache: String,
    open_words: Vec<tinyasr::Word>,
    tail_words: Vec<tinyasr::Word>,
}

impl<'m> Utterance<'m> {
    pub fn duration_secs(&self) -> f32 {
        self.total_samples as f32 / tinyasr::SAMPLE_RATE as f32
    }

    pub fn locked_lang(&self) -> Option<&str> {
        self.locked_lang.as_deref()
    }

    pub fn pcm_len(&self) -> usize {
        self.pcm.len()
    }

    /// Slices captured PCM between `[start_secs, end_secs]` (accounting for any trimmed sliding window).
    pub fn pcm_slice(&self, start_secs: f32, end_secs: f32) -> &[f32] {
        let sr = tinyasr::SAMPLE_RATE as f32;
        let s_abs = (start_secs.max(0.0) * sr) as usize;
        let e_abs = (end_secs.max(start_secs) * sr) as usize;
        if e_abs <= self.pcm_base_sample {
            return &[];
        }
        let s_rel = s_abs.saturating_sub(self.pcm_base_sample).min(self.pcm.len());
        let e_rel = e_abs.saturating_sub(self.pcm_base_sample).min(self.pcm.len());
        &self.pcm[s_rel..e_rel.max(s_rel)]
    }

    /// Trims old PCM audio well behind `keep_from_secs` during long meetings so audio RAM stays bounded (<5 MB).
    pub fn trim_before_secs(&mut self, keep_from_secs: f32) {
        if self.session.is_none() {
            return; // Pre-lock buffer is bounded directly in push().
        }
        let target_abs = (keep_from_secs.max(0.0) * tinyasr::SAMPLE_RATE as f32) as usize;
        if target_abs > self.pcm_base_sample + tinyasr::SAMPLE_RATE as usize * 30 {
            let drop_count = (target_abs - self.pcm_base_sample).min(self.pcm.len());
            self.pcm.drain(..drop_count);
            self.pcm_base_sample += drop_count;
        }
    }

    fn trim_to_max_tail(&mut self, max_samples: usize) {
        if self.pcm.len() > max_samples {
            let drop_count = self.pcm.len() - max_samples;
            self.pcm.drain(..drop_count);
            self.pcm_base_sample += drop_count;
        }
    }

    pub fn push(&mut self, router: &LanguageRouter, chunk: &[f32]) -> Result<UtteranceStep, String> {
        const SR: usize = tinyasr::SAMPLE_RATE as usize;
        const CHECK_INTERVAL: usize = SR * 3 / 10; // ~300 ms
        const SILENCE_PREROLL: usize = SR * 3 / 2; // 1.5 s pre-roll when silent
        const PRE_LOCK_MAX_WINDOW: usize = SR * 15; // 15 s max pre-lock LID buffer
        const FORCE_LOCK_ELAPSED: usize = SR * 10; // force lock <= 10 s after speech begins
        const POST_LOCK_MAX_WINDOW: usize = SR * 35; // cap PCM even during long post-lock silence

        let mut step = UtteranceStep::default();
        if chunk.is_empty() {
            return Ok(step);
        }
        self.pcm.extend_from_slice(chunk);
        self.total_samples += chunk.len();

        if self.session.is_none() {
            let is_auto = self.effective_mode.eq_ignore_ascii_case("auto");
            let should_check = !is_auto
                || self.total_samples.saturating_sub(self.last_lid_check_abs) >= CHECK_INTERVAL;

            if should_check {
                self.last_lid_check_abs = self.total_samples;

                // Incremental VAD scan over ONLY the newly arrived audio (O(1) per chunk).
                // Skip neural VAD entirely on digital/near-zero silence (saves battery and CPU).
                if is_auto && let Some(lid) = self.store.lid() {
                    let scan_start_abs = self.vad_scanned_abs.max(self.pcm_base_sample);
                    let scan_start_rel = scan_start_abs.saturating_sub(self.pcm_base_sample);
                    if scan_start_rel < self.pcm.len() {
                        let new_slice = &self.pcm[scan_start_rel..];
                        let rms = crate::wav::rms_level(new_slice);
                        if rms >= 0.0015
                            && let Some(ranges) = lid.speech_ranges(new_slice)
                        {
                            let speech_in_new: usize =
                                ranges.iter().map(|(s, e)| e.saturating_sub(*s)).sum();
                            if speech_in_new > 0 {
                                if self.pre_lock_first_speech_abs.is_none() {
                                    let first_rel = ranges.first().map(|(s, _)| *s).unwrap_or(0);
                                    self.pre_lock_first_speech_abs =
                                        Some(scan_start_abs + first_rel);
                                }
                                self.pre_lock_speech_samples += speech_in_new;
                            }
                        }
                        self.vad_scanned_abs = self.total_samples;
                    }

                    // While pure silence, keep only a short 1.5s pre-roll so 10+ min silence stays tiny & O(1).
                    // Once speech has started, NEVER drop untranscribed speech: instead we force-lock
                    // within <= 10s of first speech (well before PRE_LOCK_MAX_WINDOW) so all speech
                    // is fed into the newly created Session with exact timestamps!
                    if self.pre_lock_first_speech_abs.is_none() {
                        self.trim_to_max_tail(SILENCE_PREROLL);
                    }
                }

                let speech_secs = self.pre_lock_speech_samples as f32 / SR as f32;
                let elapsed_since_speech = self
                    .pre_lock_first_speech_abs
                    .map(|first| self.total_samples.saturating_sub(first))
                    .unwrap_or(0);
                // Force lock within ~10s of first speech (or before the buffer ever reaches 15s)
                // so untranscribed speech is NEVER evicted before language locks.
                let force_lock = self.pre_lock_speech_samples >= FORCE_LOCK_ELAPSED
                    || elapsed_since_speech >= FORCE_LOCK_ELAPSED
                    || (self.pre_lock_first_speech_abs.is_some()
                        && self.pcm.len() >= PRE_LOCK_MAX_WINDOW.saturating_sub(SR));

                // Bound LID input to at most 15 seconds of recent audio (containing first speech).
                let lid_slice = if self.pcm.len() > PRE_LOCK_MAX_WINDOW {
                    &self.pcm[self.pcm.len() - PRE_LOCK_MAX_WINDOW..]
                } else {
                    &self.pcm[..]
                };

                if let Some(decision) = router.resolve_early_bounded(
                    &self.effective_mode,
                    self.store.lid(),
                    lid_slice,
                    speech_secs,
                    force_lock,
                ) {
                    let mut new_session = self.store.create_session(&decision.lang)?;
                    self.session_start_sample = self.pcm_base_sample;
                    let events = new_session.push(&self.pcm);
                    self.locked_lang = Some(decision.lang.clone());
                    let (updated, auto_stop, committed) = self.apply_events(events);
                    self.session = Some(new_session);
                    step.lang_detected = Some(decision);
                    step.newly_committed = committed;
                    if updated {
                        step.partial = Some(self.snapshot());
                    }
                    step.should_auto_stop = auto_stop;
                }
            }
            return Ok(step);
        }

        if let Some(s) = self.session.as_mut() {
            let events = s.push(chunk);
            let (updated, auto_stop, committed) = self.apply_events(events);
            step.newly_committed = committed;
            if updated {
                step.partial = Some(self.snapshot());
            }
            step.should_auto_stop = auto_stop;
        }
        // Keep PCM bounded even during long post-lock silent stretches where no commits happen.
        self.trim_to_max_tail(POST_LOCK_MAX_WINDOW);
        Ok(step)
    }

    #[allow(dead_code)]
    pub fn finish(
        self,
        router: &mut LanguageRouter,
    ) -> Result<(FinalTranscript, Option<LangDecision>), String> {
        let res = self.finish_for_meeting(router)?;
        Ok((res.transcript, res.decision))
    }

    #[allow(dead_code)]
    pub fn finish_with_words(
        self,
        router: &mut LanguageRouter,
    ) -> Result<(FinalTranscript, Vec<tinyasr::Word>, Option<LangDecision>), String> {
        let res = self.finish_for_meeting(router)?;
        Ok((res.transcript, res.trailing_words, res.decision))
    }

    /// Finalizes the utterance, returning the transcript, trailing newly committed words (with
    /// global timestamps), and the retained PCM window with its exact `pcm_base_sample`.
    pub fn finish_for_meeting(
        mut self,
        router: &mut LanguageRouter,
    ) -> Result<MeetingFinish, String> {
        let t0 = Instant::now();
        let duration_secs = self.duration_secs();
        if self.total_samples == 0 {
            let lang = self
                .locked_lang
                .unwrap_or_else(|| router.active_languages()[0].clone());
            return Ok(MeetingFinish {
                transcript: FinalTranscript {
                    lang,
                    confidence: None,
                    text: String::new(),
                    duration_secs: 0.0,
                    decode_ms: 0,
                },
                trailing_words: Vec::new(),
                decision: None,
                pcm_window: Vec::new(),
                pcm_base_sample: 0,
            });
        }

        // Never switch language at Stop once turns were already committed or audio was trimmed.
        let keep_locked = (self.pcm_base_sample > 0 || !self.committed_words.is_empty())
            && self.locked_lang.is_some();

        let final_decision = if keep_locked {
            LangDecision {
                lang: self.locked_lang.clone().unwrap(),
                confidence: None,
                source: DecisionSource::Pinned,
            }
        } else {
            router.resolve_final(&self.effective_mode, self.store.lid(), &self.pcm)
        };

        let same_as_locked = self
            .locked_lang
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case(&final_decision.lang));

        let (text, final_words) = if same_as_locked && let Some(mut s) = self.session.take() {
            let events = s.finish();
            let (_u, _a, trailing) = self.apply_events(events);
            (self.committed_text_cache.clone(), trailing)
        } else {
            self.session = None;
            let base_secs = self.pcm_base_sample as f32 / tinyasr::SAMPLE_RATE as f32;
            let (models, canonical) = self.store.lookup_pack(&final_decision.lang)?;
            let mut tx = tinyasr::Transcription::new(models, canonical, self.store.beam)?;
            if !self.store.context_phrases.is_empty() {
                let refs: Vec<&str> = self
                    .store
                    .context_phrases
                    .iter()
                    .map(String::as_str)
                    .collect();
                tx.set_context_phrases(&refs, self.store.context_score);
            }
            tx.push(&self.pcm);
            tx.finish();
            let mut all_words = Vec::new();
            for piece in tx {
                for mut w in piece {
                    w.start += base_secs;
                    w.end += base_secs;
                    all_words.push(w);
                }
            }
            let joined = join_words(&all_words);
            (joined, all_words)
        };

        let report_decision = if final_decision.source != DecisionSource::Pinned {
            Some(final_decision.clone())
        } else {
            None
        };

        Ok(MeetingFinish {
            transcript: FinalTranscript {
                lang: final_decision.lang,
                confidence: final_decision.confidence,
                text,
                duration_secs,
                decode_ms: t0.elapsed().as_millis() as u64,
            },
            trailing_words: final_words,
            decision: report_decision,
            pcm_window: self.pcm,
            pcm_base_sample: self.pcm_base_sample,
        })
    }

    fn snapshot(&self) -> PartialSnapshot {
        PartialSnapshot {
            lang: self.locked_lang.clone().unwrap_or_default(),
            committed: self.committed_text_cache.clone(),
            open: join_words(&self.open_words),
            tail: join_words(&self.tail_words),
        }
    }

    fn apply_events(&mut self, events: Vec<tinyasr::Event>) -> (bool, bool, Vec<tinyasr::Word>) {
        let mut updated = false;
        let mut should_auto_stop = false;
        let mut newly_committed = Vec::new();
        let offset_secs = self.session_start_sample as f32 / tinyasr::SAMPLE_RATE as f32;

        for ev in events {
            match ev {
                tinyasr::Event::Commit(mut words) => {
                    if !words.is_empty() {
                        if offset_secs > 0.0 {
                            for w in &mut words {
                                w.start += offset_secs;
                                w.end += offset_secs;
                            }
                        }
                        append_words_to_string(&mut self.committed_text_cache, &words);
                        newly_committed.extend(words.iter().cloned());
                        self.committed_words.extend(words);
                        self.open_words.clear();
                        self.tail_words.clear();
                        updated = true;
                    }
                }
                tinyasr::Event::Replace(mut words) => {
                    if offset_secs > 0.0 {
                        for w in &mut words {
                            w.start += offset_secs;
                            w.end += offset_secs;
                        }
                    }
                    self.committed_words = words;
                    self.committed_text_cache = join_words(&self.committed_words);
                    self.open_words.clear();
                    self.tail_words.clear();
                    updated = true;
                }
                tinyasr::Event::Partial { open, tail } => {
                    self.open_words = open;
                    self.tail_words = tail;
                    updated = true;
                }
                tinyasr::Event::Eou { p, .. } => {
                    let has_speech = !self.committed_words.is_empty()
                        || !self.open_words.is_empty()
                        || !self.tail_words.is_empty();
                    if self.auto_stop && has_speech && p >= self.store.eou_threshold {
                        should_auto_stop = true;
                    }
                }
            }
        }
        (updated, should_auto_stop, newly_committed)
    }
}

fn append_words_to_string(out: &mut String, words: &[tinyasr::Word]) {
    for w in words {
        let t = w.text.as_str();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() && !w.join && !out.ends_with('\n') && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(t);
    }
    let trimmed_end = out.trim_end().len();
    out.truncate(trimmed_end);
}

/// Joins TinyASR `Word` tokens cleanly, honoring each word's `join` flag (newlines, CJK, etc.).
pub fn join_words(words: &[tinyasr::Word]) -> String {
    let mut out = String::new();
    for w in words {
        let t = w.text.as_str();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() && !w.join && !out.ends_with('\n') && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(t);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_words_respecting_join_flag() {
        let words = vec![
            tinyasr::Word { text: "Moi,".into(), start: 0.0, end: 0.3, join: false },
            tinyasr::Word { text: "mitä".into(), start: 0.3, end: 0.6, join: false },
            tinyasr::Word { text: "kuuluu?".into(), start: 0.6, end: 1.0, join: false },
            tinyasr::Word { text: "\n\n".into(), start: 1.0, end: 1.0, join: true },
            tinyasr::Word { text: "Hyvää!".into(), start: 1.2, end: 1.6, join: false },
        ];
        assert_eq!(join_words(&words), "Moi, mitä kuuluu?\n\nHyvää!");
    }

    #[test]
    fn ten_minutes_of_silence_in_auto_mode_stays_fast_and_bounded() {
        let models_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        if !models_dir.join(VAD_FILE).exists() || !models_dir.join(LID_FILE).exists() {
            return;
        }
        let mut cfg = Config::default();
        cfg.general.models_dir = Some(models_dir);
        let store = ModelStore::load(&cfg).expect("load store");
        let mut router = LanguageRouter::new(&cfg.languages, store.loaded_languages());
        let mut utt = store.begin_utterance(&router, Some("auto"), Some(false)).expect("begin");

        let t0 = Instant::now();
        let silence_chunk = vec![0.0_f32; 16_000]; // 1s silence
        for _ in 0..600 {
            utt.push(&router, &silence_chunk).expect("push silence");
        }
        let elapsed = t0.elapsed();
        assert!(
            elapsed.as_secs_f32() < 5.0,
            "10 min silence took too long: {elapsed:?}"
        );
        // Pre-roll stays bounded (~1.5s + 1s chunk <= 40k samples).
        assert!(utt.pcm_len() <= 48_000, "unbounded PCM: {}", utt.pcm_len());

        // Also push 10s of low-amplitude non-zero noise (above RMS gate) and verify
        // incremental VAD stays O(1) and PCM stays bounded.
        let noise_chunk: Vec<f32> = (0..16_000u32)
            .map(|i| (((i.wrapping_mul(1103515245).wrapping_add(12345)) >> 16) as f32 / 32768.0 - 1.0) * 0.004)
            .collect();
        for _ in 0..10 {
            utt.push(&router, &noise_chunk).expect("push noise");
        }
        assert!(utt.pcm_len() <= 48_000, "unbounded PCM after noise: {}", utt.pcm_len());

        // Follow with real speech WAV and verify timestamps are offset past 600s!
        let wav_path = std::path::Path::new("/usr/share/sounds/alsa/Front_Center.wav");
        if wav_path.exists() {
            let speech = crate::wav::read_wav_16k_mono(wav_path).expect("read wav");
            for chunk in speech.chunks(3200) {
                utt.push(&router, chunk).expect("push speech");
            }
            let fin = utt.finish_for_meeting(&mut router).expect("finish");
            assert!(!fin.transcript.text.is_empty());
            if let Some(first) = fin.trailing_words.first() {
                assert!(
                    first.start >= 598.0,
                    "expected timestamp near 600s, got {}",
                    first.start
                );
                let slice = fin.pcm_slice(first.start, first.end + 0.1);
                assert!(!slice.is_empty(), "trailing pcm_slice should be non-empty");
            }
        }
    }

    #[test]
    fn auto_mode_preserves_speech_across_long_pauses_and_early_stop() {
        let models_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        let wav_path = std::path::Path::new("/usr/share/sounds/alsa/Front_Center.wav");
        if !models_dir.join(VAD_FILE).exists()
            || !models_dir.join(LID_FILE).exists()
            || !wav_path.exists()
        {
            return;
        }
        let mut cfg = Config::default();
        cfg.general.models_dir = Some(models_dir);
        // Set very high early_confidence so early LID does NOT immediately lock on the short 1.4s clip;
        // this exercises the exact bug where 1.4s speech + 20s/60s silence previously dropped the first clip!
        cfg.languages.early_confidence = 0.99;
        cfg.languages.default = "en".to_string();

        let store = ModelStore::load(&cfg).expect("load store");
        let speech = crate::wav::read_wav_16k_mono(wav_path).expect("read wav");
        let silence_1s = vec![0.0_f32; 16_000];

        // Case A: short speech + 20s silence + speech -> BOTH sentences must survive!
        let mut router = LanguageRouter::new(&cfg.languages, store.loaded_languages());
        let mut utt = store.begin_utterance(&router, Some("auto"), Some(false)).expect("begin");
        for chunk in speech.chunks(3200) {
            utt.push(&router, chunk).expect("push first speech");
        }
        for _ in 0..20 {
            utt.push(&router, &silence_1s).expect("push 20s silence");
        }
        assert!(
            utt.locked_lang().is_some(),
            "should have force-locked within <= 10s of first speech"
        );
        for chunk in speech.chunks(3200) {
            utt.push(&router, chunk).expect("push second speech");
        }
        let fin = utt.finish_for_meeting(&mut router).expect("finish 20s");
        let lower = fin.transcript.text.to_lowercase();
        assert!(
            lower.matches("front").count() >= 2 || lower.matches("center").count() >= 2,
            "lost first sentence across 20s pause! got: {:?}",
            fin.transcript.text
        );

        // Case B: short speech + 60s silence + speech -> BOTH sentences survive & RAM stays bounded!
        let mut router60 = LanguageRouter::new(&cfg.languages, store.loaded_languages());
        let mut utt60 = store.begin_utterance(&router60, Some("auto"), Some(false)).expect("begin");
        for chunk in speech.chunks(3200) {
            utt60.push(&router60, chunk).expect("push first speech");
        }
        for _ in 0..60 {
            utt60.push(&router60, &silence_1s).expect("push 60s silence");
        }
        assert!(utt60.pcm_len() <= 35 * 16_000 + 16_000, "PCM unbounded after 60s");
        for chunk in speech.chunks(3200) {
            utt60.push(&router60, chunk).expect("push second speech");
        }
        let fin60 = utt60.finish_for_meeting(&mut router60).expect("finish 60s");
        let lower60 = fin60.transcript.text.to_lowercase();
        assert!(
            lower60.matches("front").count() >= 2 || lower60.matches("center").count() >= 2,
            "lost first sentence across 60s pause! got: {:?}",
            fin60.transcript.text
        );

        // Case C: stop BEFORE any lock (only 1.4s speech + 2s silence).
        let mut router_early = LanguageRouter::new(&cfg.languages, store.loaded_languages());
        let mut utt_early = store
            .begin_utterance(&router_early, Some("auto"), Some(false))
            .expect("begin");
        for chunk in speech.chunks(3200) {
            utt_early.push(&router_early, chunk).expect("push early");
        }
        for _ in 0..2 {
            utt_early.push(&router_early, &silence_1s).expect("push 2s silence");
        }
        assert!(utt_early.locked_lang().is_none(), "expected unlocked before stop");
        let fin_early = utt_early.finish_for_meeting(&mut router_early).expect("finish early");
        assert!(
            fin_early.transcript.text.to_lowercase().contains("front")
                || fin_early.transcript.text.to_lowercase().contains("center"),
            "lost speech on early stop before lock! got: {:?}",
            fin_early.transcript.text
        );
    }
}
