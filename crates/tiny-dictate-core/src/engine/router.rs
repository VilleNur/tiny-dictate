use crate::config::LanguagesConfig;

/// Explains why a particular language was selected for an utterance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionSource {
    Pinned,
    EarlyLid,
    FinalLid,
    Fallback,
}

#[derive(Debug, Clone)]
pub struct LangDecision {
    pub lang: String,
    pub confidence: Option<f32>,
    pub source: DecisionSource,
}

/// Manages language mode (`"auto"` vs pinned single language) and non-gimmicky dual-language
/// routing via TinyASR's built-in `tinylid` model.
pub struct LanguageRouter {
    mode: String,
    active: Vec<String>,
    default_lang: String,
    sticky_fallback: bool,
    last_confident_lang: Option<String>,
    early_detect_speech_secs: f32,
    early_confidence: f32,
    final_confidence: f32,
}

impl LanguageRouter {
    pub fn new(cfg: &LanguagesConfig, loaded_langs: &[String]) -> Self {
        let active: Vec<String> = if loaded_langs.is_empty() {
            cfg.active.clone()
        } else {
            cfg.active
                .iter()
                .filter(|l| loaded_langs.iter().any(|x| x.eq_ignore_ascii_case(l)))
                .cloned()
                .collect()
        };

        let default_lang = if active.iter().any(|l| l.eq_ignore_ascii_case(&cfg.default)) {
            cfg.default.clone()
        } else {
            active
                .first()
                .cloned()
                .unwrap_or_else(|| cfg.default.clone())
        };

        let mode = if cfg.mode.eq_ignore_ascii_case("auto") && active.len() > 1 {
            "auto".to_string()
        } else if active.iter().any(|l| l.eq_ignore_ascii_case(&cfg.mode)) {
            cfg.mode.clone()
        } else if active.len() == 1 {
            active[0].clone()
        } else {
            "auto".to_string()
        };

        Self {
            mode,
            active,
            default_lang,
            sticky_fallback: cfg.sticky_fallback,
            last_confident_lang: None,
            early_detect_speech_secs: cfg.early_detect_speech_secs.max(0.25),
            early_confidence: cfg.early_confidence.clamp(0.5, 0.99),
            final_confidence: cfg.final_confidence.clamp(0.5, 0.99),
        }
    }

    pub fn mode(&self) -> &str {
        &self.mode
    }

    pub fn active_languages(&self) -> &[String] {
        &self.active
    }

    pub fn last_detected_lang(&self) -> Option<&str> {
        self.last_confident_lang.as_deref()
    }

    pub fn set_mode(&mut self, mode: &str) -> Result<String, String> {
        let trimmed = mode.trim();
        if trimmed.eq_ignore_ascii_case("auto") {
            if self.active.len() < 2 {
                return Err(format!(
                    "'auto' mode requires at least 2 active languages (currently loaded: {:?})",
                    self.active
                ));
            }
            self.mode = "auto".to_string();
            return Ok(self.mode.clone());
        }

        if let Some(matched) = self.active.iter().find(|l| l.eq_ignore_ascii_case(trimmed)) {
            self.mode = matched.clone();
            return Ok(self.mode.clone());
        }

        Err(format!(
            "language '{trimmed}' is not loaded. Loaded languages: {} (or 'auto')",
            self.active.join(", ")
        ))
    }

    /// Cycles: `auto -> active[0] -> active[1] -> ... -> auto`.
    pub fn cycle_mode(&mut self) -> String {
        if self.active.len() <= 1 {
            return self.mode.clone();
        }
        if self.mode.eq_ignore_ascii_case("auto") {
            self.mode = self.active[0].clone();
        } else if let Some(idx) = self
            .active
            .iter()
            .position(|l| l.eq_ignore_ascii_case(&self.mode))
        {
            if idx + 1 < self.active.len() {
                self.mode = self.active[idx + 1].clone();
            } else {
                self.mode = "auto".to_string();
            }
        } else {
            self.mode = "auto".to_string();
        }
        self.mode.clone()
    }

    /// Adds a language to the active set (idempotent). If moving from 1 -> 2 languages,
    /// leaves mode as-is unless `prefer_auto` is true.
    pub fn add_language(&mut self, code: &str, prefer_auto: bool) {
        let code = code.trim().to_ascii_lowercase();
        if !self.active.iter().any(|l| l.eq_ignore_ascii_case(&code)) {
            self.active.push(code);
        }
        if prefer_auto && self.active.len() >= 2 {
            self.mode = "auto".to_string();
        }
    }

    /// Removes a language from the active set (refuses to remove the last remaining language).
    pub fn remove_language(&mut self, code: &str) -> Result<(), String> {
        let code = code.trim();
        let Some(pos) = self.active.iter().position(|l| l.eq_ignore_ascii_case(code)) else {
            return Err(format!("language '{code}' is not in active languages"));
        };
        if self.active.len() <= 1 {
            return Err("cannot remove the last active language".to_string());
        }
        self.active.remove(pos);

        if self.default_lang.eq_ignore_ascii_case(code) {
            self.default_lang = self.active[0].clone();
        }
        if self
            .last_confident_lang
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case(code))
        {
            self.last_confident_lang = None;
        }
        if self.active.len() == 1 || self.mode.eq_ignore_ascii_case(code) {
            self.mode = if self.active.len() >= 2 {
                "auto".to_string()
            } else {
                self.active[0].clone()
            };
        }
        Ok(())
    }

    /// Resolves effective mode considering an optional one-shot override on `start`.
    pub fn effective_mode<'a>(&'a self, override_mode: Option<&'a str>) -> Result<&'a str, String> {
        let Some(m) = override_mode else {
            return Ok(&self.mode);
        };
        let m = m.trim();
        if m.eq_ignore_ascii_case("auto") {
            return Ok("auto");
        }
        if let Some(found) = self.active.iter().find(|l| l.eq_ignore_ascii_case(m)) {
            return Ok(found.as_str());
        }
        Err(format!(
            "requested language '{m}' is not loaded (available: {})",
            self.active.join(", ")
        ))
    }

    pub fn early_detect_speech_secs(&self) -> f32 {
        self.early_detect_speech_secs
    }

    pub fn fallback_language(&self) -> String {
        if self.sticky_fallback {
            self.last_confident_lang
                .clone()
                .unwrap_or_else(|| self.default_lang.clone())
        } else {
            self.default_lang.clone()
        }
    }

    /// Stage 1 (during live capture): returns `Some` when we can start streaming immediately
    /// (pinned language, or `tinylid` saw enough speech with high confidence, or `force_lock`
    /// after ~10s of speech without reaching `early_confidence`).
    /// Expects `recent_pcm` to already be bounded (e.g. <= 15s) and `accumulated_speech_secs`
    /// to come from incremental VAD so this never scales quadratically.
    pub fn resolve_early_bounded(
        &self,
        effective_mode: &str,
        lid: Option<&tinyasr::lid::Model>,
        recent_pcm: &[f32],
        accumulated_speech_secs: f32,
        force_lock: bool,
    ) -> Option<LangDecision> {
        if !effective_mode.eq_ignore_ascii_case("auto") || self.active.len() == 1 {
            let lang = if effective_mode.eq_ignore_ascii_case("auto") {
                self.active[0].clone()
            } else {
                effective_mode.to_string()
            };
            return Some(LangDecision {
                lang,
                confidence: None,
                source: DecisionSource::Pinned,
            });
        }

        let Some(lid) = lid else {
            return Some(LangDecision {
                lang: self.fallback_language(),
                confidence: None,
                source: DecisionSource::Fallback,
            });
        };

        if accumulated_speech_secs < self.early_detect_speech_secs && !force_lock {
            return None;
        }

        let candidates: Vec<&str> = self.active.iter().map(String::as_str).collect();
        if let Some((lang, prob)) = lid.detect(recent_pcm, &candidates) {
            if prob >= self.early_confidence || force_lock {
                return Some(LangDecision {
                    lang,
                    confidence: Some(prob),
                    source: if prob >= self.early_confidence {
                        DecisionSource::EarlyLid
                    } else {
                        DecisionSource::Fallback
                    },
                });
            }
        } else if force_lock {
            return Some(LangDecision {
                lang: self.fallback_language(),
                confidence: None,
                source: DecisionSource::Fallback,
            });
        }

        None
    }

    /// Backwards-compatible Stage 1 helper.
    #[allow(dead_code)]
    pub fn resolve_early(
        &self,
        effective_mode: &str,
        lid: Option<&tinyasr::lid::Model>,
        pcm: &[f32],
    ) -> Option<LangDecision> {
        let speech_secs = lid
            .and_then(|m| m.speech(pcm))
            .map(|s| s.len() as f32 / tinyasr::SAMPLE_RATE as f32)
            .unwrap_or(0.0);
        self.resolve_early_bounded(effective_mode, lid, pcm, speech_secs, false)
    }

    /// Stage 2 (on PTT release / stop): picks the final language over the complete utterance.
    pub fn resolve_final(
        &mut self,
        effective_mode: &str,
        lid: Option<&tinyasr::lid::Model>,
        pcm: &[f32],
    ) -> LangDecision {
        if !effective_mode.eq_ignore_ascii_case("auto") || self.active.len() == 1 {
            let lang = if effective_mode.eq_ignore_ascii_case("auto") {
                self.active[0].clone()
            } else {
                effective_mode.to_string()
            };
            return LangDecision {
                lang,
                confidence: None,
                source: DecisionSource::Pinned,
            };
        }

        if let Some(lid) = lid {
            let candidates: Vec<&str> = self.active.iter().map(String::as_str).collect();
            if let Some((lang, prob)) = lid.detect(pcm, &candidates)
                && prob >= self.final_confidence
            {
                self.last_confident_lang = Some(lang.clone());
                return LangDecision {
                    lang,
                    confidence: Some(prob),
                    source: DecisionSource::FinalLid,
                };
            }
        }

        // Ambiguous or very short utterance: use sticky fallback (if enabled) or default language.
        let fallback = if self.sticky_fallback {
            self.last_confident_lang
                .clone()
                .unwrap_or_else(|| self.default_lang.clone())
        } else {
            self.default_lang.clone()
        };

        LangDecision {
            lang: fallback,
            confidence: None,
            source: DecisionSource::Fallback,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_auto_fi_en_auto() {
        let cfg = LanguagesConfig::default();
        let loaded = vec!["fi".to_string(), "en".to_string()];
        let mut r = LanguageRouter::new(&cfg, &loaded);
        assert_eq!(r.mode(), "auto");
        assert_eq!(r.cycle_mode(), "fi");
        assert_eq!(r.cycle_mode(), "en");
        assert_eq!(r.cycle_mode(), "auto");
    }

    #[test]
    fn fallback_respects_sticky_setting() {
        let cfg = LanguagesConfig::default();
        let loaded = vec!["fi".to_string(), "en".to_string()];
        let mut r = LanguageRouter::new(&cfg, &loaded);
        let d = r.resolve_final("auto", None, &[]);
        assert_eq!(d.lang, "fi");
        assert_eq!(d.source, DecisionSource::Fallback);
    }
}
