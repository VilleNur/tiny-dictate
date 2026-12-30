use crate::config::PipelineConfig;
use std::collections::BTreeMap;

/// Metadata passed through every post-processing stage and output sink.
#[derive(Debug, Clone)]
pub struct TranscriptContext {
    pub lang: String,
    pub confidence: Option<f32>,
}

/// Extensible text post-processor trait.
/// Implement this to add voice commands, snippet expansion, or LLM cleanup later.
pub trait PostProcessor: Send + Sync {
    #[allow(dead_code)]
    fn name(&self) -> &'static str;
    fn process(&self, text: String, ctx: &TranscriptContext) -> String;
}

/// Ordered chain of `PostProcessor` stages applied to finalized text before output.
pub struct Pipeline {
    stages: Vec<Box<dyn PostProcessor>>,
}

impl Pipeline {
    pub fn from_config(cfg: &PipelineConfig) -> Self {
        let mut stages: Vec<Box<dyn PostProcessor>> = vec![Box::new(WhitespaceNormalizer)];
        if !cfg.replacements.is_empty() {
            stages.push(Box::new(ReplacementsProcessor::new(
                cfg.replacements.clone(),
            )));
        }
        if cfg.trailing_space {
            stages.push(Box::new(TrailingSpaceProcessor));
        }
        Self { stages }
    }

    #[allow(dead_code)]
    pub fn push_stage(&mut self, stage: Box<dyn PostProcessor>) {
        self.stages.push(stage);
    }

    pub fn run(&self, mut text: String, ctx: &TranscriptContext) -> String {
        for stage in &self.stages {
            text = stage.process(text, ctx);
        }
        text
    }
}

struct WhitespaceNormalizer;

impl PostProcessor for WhitespaceNormalizer {
    fn name(&self) -> &'static str {
        "whitespace"
    }

    fn process(&self, text: String, _ctx: &TranscriptContext) -> String {
        // Collapse repeated horizontal spaces while preserving newlines from tinypar.
        let mut out = String::with_capacity(text.len());
        let mut prev_space = false;
        for ch in text.trim().chars() {
            if ch == ' ' || ch == '\t' {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                prev_space = false;
                out.push(ch);
            }
        }
        out
    }
}

struct ReplacementsProcessor {
    rules: Vec<(String, String)>,
}

impl ReplacementsProcessor {
    fn new(map: BTreeMap<String, String>) -> Self {
        // Longest pattern first so multi-word phrases take precedence.
        let mut rules: Vec<(String, String)> = map
            .into_iter()
            .filter(|(k, _)| !k.is_empty())
            .collect();
        rules.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
        Self { rules }
    }
}

impl PostProcessor for ReplacementsProcessor {
    fn name(&self) -> &'static str {
        "replacements"
    }

    fn process(&self, mut text: String, _ctx: &TranscriptContext) -> String {
        for (needle, replacement) in &self.rules {
            text = replace_case_insensitive(&text, needle, replacement);
        }
        text
    }
}

struct TrailingSpaceProcessor;

impl PostProcessor for TrailingSpaceProcessor {
    fn name(&self) -> &'static str {
        "trailing_space"
    }

    fn process(&self, mut text: String, _ctx: &TranscriptContext) -> String {
        if !text.is_empty() && !text.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        text
    }
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let needle_lower = needle.to_lowercase();
    if needle_lower.is_empty() {
        return haystack.to_string();
    }
    let hay_chars: Vec<char> = haystack.chars().collect();
    let needle_chars: Vec<char> = needle_lower.chars().collect();
    let nlen = needle_chars.len();
    if nlen > hay_chars.len() {
        return haystack.to_string();
    }

    let mut out = String::with_capacity(haystack.len());
    let mut i = 0;
    while i < hay_chars.len() {
        if i + nlen <= hay_chars.len() {
            let matches = (0..nlen).all(|j| {
                let mut lc = hay_chars[i + j].to_lowercase();
                lc.next() == Some(needle_chars[j]) && lc.next().is_none()
            });
            if matches {
                out.push_str(replacement);
                i += nlen;
                continue;
            }
        }
        out.push(hay_chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_normalizes_replaces_and_appends_space() {
        let mut replacements = BTreeMap::new();
        replacements.insert("tiny asr".to_string(), "TinyASR".to_string());
        let cfg = PipelineConfig {
            trailing_space: true,
            replacements,
        };
        let p = Pipeline::from_config(&cfg);
        let ctx = TranscriptContext {
            lang: "en".into(),
            confidence: Some(0.95),
        };
        assert_eq!(
            p.run("  Hello   tiny ASR!  ".into(), &ctx),
            "Hello TinyASR! "
        );
    }
}
