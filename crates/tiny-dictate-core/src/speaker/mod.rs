//! Pure-Rust voice speaker diarization & named voiceprint enrollment powered by
//! WeSpeaker ResNet34-LM ONNX via `tract-onnx`.
//! Lazy-loaded only when speaker diarization is enabled (0 RAM and 0 CPU when disabled).

use crate::protocol::VoiceProfileInfo;
use crate::wav;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::fs;
use std::path::Path;
use std::time::Instant;
use tract_onnx::prelude::*;

pub const SPEAKER_MODEL_FILE: &str = "speaker_wespeaker.onnx";
pub const SPEAKER_MODEL_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx";

type RunnableModel = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

pub const MAX_VOICE_PROTOTYPES: usize = 6;
/// Minimum cosine similarity to consider solo/owner audio the same speaker before adapting.
pub const OWNER_ADAPT_MIN_SIM: f32 = 0.42;
/// Maximum cosine similarity above which a new sample is already well-covered (skip redundant churn).
pub const OWNER_ADAPT_MAX_SIM: f32 = 0.84;
/// Minimum duration (2.0s at 16 kHz) for safe passive owner adaptation.
const OWNER_ADAPT_MIN_SAMPLES: usize = (tinyasr::SAMPLE_RATE as usize) * 2;
/// Minimum RMS level to skip silent/noisy clips during passive adaptation.
const OWNER_ADAPT_MIN_RMS: f32 = 0.015;

/// Saved named voiceprint (`voices.json`, ~1–6 KB per person).
/// Stores up to [`MAX_VOICE_PROTOTYPES`] distinct acoustic prototypes (e.g. desk headset,
/// reverberant meeting room, phone mic) and matches by `max(cosine_sim)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceProfile {
    pub name: String,
    /// Legacy single-vector field preserved for seamless migration of existing `voices.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedding: Vec<f32>,
    /// Multi-prototype L2-normalized embeddings capturing different rooms, mics, and noise floors.
    #[serde(default)]
    pub embeddings: Vec<Vec<f32>>,
    pub samples_count: usize,
}

impl VoiceProfile {
    pub fn prototypes(&self) -> Vec<&[f32]> {
        if !self.embeddings.is_empty() {
            self.embeddings
                .iter()
                .filter(|v| !v.is_empty())
                .map(Vec::as_slice)
                .collect()
        } else if !self.embedding.is_empty() {
            vec![self.embedding.as_slice()]
        } else {
            Vec::new()
        }
    }

    pub fn normalize_layout(&mut self) {
        if self.embeddings.is_empty() && !self.embedding.is_empty() {
            let mut v = std::mem::take(&mut self.embedding);
            l2_normalize(&mut v);
            self.embeddings.push(v);
        } else {
            self.embedding.clear();
            for v in &mut self.embeddings {
                l2_normalize(v);
            }
            self.embeddings.retain(|v| !v.is_empty());
        }
    }

    pub fn info(&self) -> VoiceProfileInfo {
        VoiceProfileInfo {
            name: self.name.clone(),
            samples_count: self.samples_count,
            prototypes_count: self.prototypes().len(),
        }
    }

    /// Maximum cosine similarity between `emb` and any stored prototype for this speaker.
    pub fn max_similarity(&self, emb: &[f32]) -> Option<f32> {
        let mut best: Option<f32> = None;
        for proto in self.prototypes() {
            if proto.len() == emb.len() {
                let sim = cosine_sim(emb, proto);
                best = Some(best.map_or(sim, |b| b.max(sim)));
            }
        }
        best
    }
}

/// Result of loading `voices.json`.
/// When `save_blocked` is true (e.g. file unreadable or quarantine rename failed), callers must
/// refuse to overwrite `voices.json` so user voiceprints are never wiped.
#[derive(Debug, Clone)]
pub struct VoicesLoadOutcome {
    pub voices: Vec<VoiceProfile>,
    pub error: Option<String>,
    pub save_blocked: bool,
}

/// Validates raw UTF-8 JSON bytes representing a `voices.json` file (supporting both the current
/// multi-prototype `embeddings` layout and the legacy single-vector `embedding` layout).
pub fn validate_voices_json(raw: &[u8]) -> Result<Vec<VoiceProfile>, String> {
    let text = std::str::from_utf8(raw)
        .map_err(|e| format!("voices.json is not valid UTF-8: {e}"))?;
    let mut list: Vec<VoiceProfile> = serde_json::from_str(text)
        .map_err(|e| format!("invalid voices.json format: {e}"))?;
    if list.is_empty() {
        return Err("voices.json contains no voiceprints".to_string());
    }
    let mut expected_dim: Option<usize> = None;
    for (idx, vp) in list.iter_mut().enumerate() {
        let trimmed = vp.name.trim();
        if trimmed.is_empty() {
            return Err(format!("voiceprint entry {idx} has an empty name"));
        }
        vp.name = trimmed.to_string();
        let protos: Vec<&[f32]> = vp.prototypes();
        if protos.is_empty() {
            return Err(format!(
                "voiceprint '{}' has no valid embeddings or embedding array",
                vp.name
            ));
        }
        for vec in protos {
            if !(64..=2048).contains(&vec.len()) {
                return Err(format!(
                    "voiceprint '{}' has unexpected embedding length {}",
                    vp.name,
                    vec.len()
                ));
            }
            if let Some(dim) = expected_dim {
                if vec.len() != dim {
                    return Err(format!(
                        "voiceprint '{}' embedding length {} does not match {dim}",
                        vp.name,
                        vec.len()
                    ));
                }
            } else {
                expected_dim = Some(vec.len());
            }
            if vec.iter().any(|x| !x.is_finite()) {
                return Err(format!(
                    "voiceprint '{}' contains non-finite embedding value",
                    vp.name
                ));
            }
        }
        vp.normalize_layout();
        if vp.samples_count == 0 {
            vp.samples_count = vp.embeddings.len().max(1);
        }
    }
    Ok(list)
}

/// Loads saved voiceprints from `path` by reading raw bytes first so invalid UTF-8 is quarantined
/// just like corrupt JSON. If reading or the quarantine rename fails, sets `save_blocked = true`
/// so later saves never overwrite the unquarantined file.
pub fn load_voices_checked(path: &Path) -> VoicesLoadOutcome {
    if !path.exists() {
        return VoicesLoadOutcome {
            voices: Vec::new(),
            error: None,
            save_blocked: false,
        };
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return VoicesLoadOutcome {
                voices: Vec::new(),
                error: Some(format!(
                    "failed reading {} ({e}); voiceprint saves blocked to avoid data loss",
                    path.display()
                )),
                save_blocked: true,
            };
        }
    };
    let parsed: Result<Vec<VoiceProfile>, String> = std::str::from_utf8(&bytes)
        .map_err(|e| format!("invalid UTF-8: {e}"))
        .and_then(|s| serde_json::from_str::<Vec<VoiceProfile>>(s).map_err(|e| e.to_string()));
    match parsed {
        Ok(mut list) => {
            for v in &mut list {
                v.normalize_layout();
            }
            VoicesLoadOutcome {
                voices: list,
                error: None,
                save_blocked: false,
            }
        }
        Err(e) => {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup = path.with_extension(format!("json.corrupt-{ts}"));
            match fs::rename(path, &backup) {
                Ok(()) => VoicesLoadOutcome {
                    voices: Vec::new(),
                    error: Some(format!(
                        "voices.json was corrupt ({e}) and moved to {}",
                        backup.display()
                    )),
                    save_blocked: false,
                },
                Err(re) => VoicesLoadOutcome {
                    voices: Vec::new(),
                    error: Some(format!(
                        "voices.json was corrupt ({e}) and could not be quarantined ({re}); voiceprint saves blocked to avoid data loss"
                    )),
                    save_blocked: true,
                },
            }
        }
    }
}

pub fn load_voices(path: &Path) -> Vec<VoiceProfile> {
    load_voices_checked(path).voices
}

pub fn save_voices(path: &Path, voices: &[VoiceProfile]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create voices dir {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(voices)
        .map_err(|e| format!("failed to serialize voices: {e}"))?;
    crate::archive::atomic_write_file(path, &json)
}

/// Inserts or refines a named multi-prototype voiceprint.
/// - If the new sample closely matches an existing prototype (`sim >= 0.86`), refines that prototype.
/// - Otherwise adds a new prototype up to [`MAX_VOICE_PROTOTYPES`] to cover distinct rooms/mics.
/// - Once full, blends into the closest prototype so all acoustic clusters stay represented.
pub fn upsert_voice(voices: &mut Vec<VoiceProfile>, name: &str, mut emb: Vec<f32>) {
    if emb.is_empty() {
        return;
    }
    l2_normalize(&mut emb);
    let trimmed = name.trim();
    if let Some(existing) = voices
        .iter_mut()
        .find(|v| v.name.eq_ignore_ascii_case(trimmed))
    {
        existing.normalize_layout();
        existing.name = trimmed.to_string();

        // Discard mismatched dimensions if model changed.
        if existing
            .embeddings
            .first()
            .is_some_and(|first| first.len() != emb.len())
        {
            existing.embeddings = vec![emb];
            existing.samples_count = 1;
            return;
        }

        let mut best_idx: Option<usize> = None;
        let mut best_sim: f32 = -1.0;
        for (i, proto) in existing.embeddings.iter().enumerate() {
            let sim = cosine_sim(&emb, proto);
            if sim > best_sim {
                best_sim = sim;
                best_idx = Some(i);
            }
        }

        if let Some(idx) = best_idx
            && (best_sim >= 0.86 || existing.embeddings.len() >= MAX_VOICE_PROTOTYPES)
        {
            let proto = &mut existing.embeddings[idx];
            for (a, &b) in proto.iter_mut().zip(emb.iter()) {
                *a = (*a * 3.0 + b) / 4.0;
            }
            l2_normalize(proto);
        } else {
            existing.embeddings.push(emb);
        }
        existing.samples_count += 1;
    } else {
        voices.push(VoiceProfile {
            name: trimmed.to_string(),
            embedding: Vec::new(),
            embeddings: vec![emb],
            samples_count: 1,
        });
    }
}

/// Safely adapts an enrolled owner's voiceprint from guaranteed-owner audio (solo PTT dictation or
/// local mic channel in `mic_and_system` calls). Returns `Ok(true)` if a new prototype was learned.
/// Never learns from silence, short clips (<2s), or voices too dissimilar (`< 0.42`) to the owner.
pub fn maybe_adapt_owner_voice(
    model: &SpeakerModel,
    voices: &mut Vec<VoiceProfile>,
    owner_name: &str,
    pcm: &[f32],
) -> Result<bool, String> {
    let trimmed = owner_name.trim();
    if trimmed.is_empty() || pcm.len() < OWNER_ADAPT_MIN_SAMPLES {
        return Ok(false);
    }
    if wav::rms_level(pcm) < OWNER_ADAPT_MIN_RMS {
        return Ok(false);
    }
    let Some(existing_sim_check) = voices
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case(trimmed))
    else {
        return Ok(false);
    };

    // Cap to at most 8 seconds of audio so embedding extraction stays ~15–30 ms.
    let max_samples = (tinyasr::SAMPLE_RATE as usize) * 8;
    let slice = if pcm.len() > max_samples {
        &pcm[..max_samples]
    } else {
        pcm
    };
    let emb = model.embed(slice)?;
    let Some(best_sim) = existing_sim_check.max_similarity(&emb) else {
        return Ok(false);
    };

    if !(OWNER_ADAPT_MIN_SIM..=OWNER_ADAPT_MAX_SIM).contains(&best_sim) {
        return Ok(false);
    }
    upsert_voice(voices, trimmed, emb);
    Ok(true)
}

/// Loaded WeSpeaker ResNet34-LM embedding extractor (`[1, T, 80]` Kaldi fbank -> 256-D L2-normalized embedding).
pub struct SpeakerModel {
    plan: RunnableModel,
    fbank: KaldiFbank80,
}

impl SpeakerModel {
    pub fn load(path: &Path) -> Result<Self, String> {
        let t0 = Instant::now();
        let mut raw = tract_onnx::onnx()
            .model_for_path(path)
            .map_err(|e| format!("failed to parse speaker ONNX {}: {e}", path.display()))?;

        let t_sym = raw.symbols.sym("T");
        raw.set_input_fact(
            0,
            InferenceFact::dt_shape(
                f32::datum_type(),
                tvec![TDim::from(1), TDim::from(t_sym), TDim::from(80)],
            ),
        )
        .map_err(|e| format!("failed setting speaker model input shape: {e}"))?;

        let plan = raw
            .into_typed()
            .map_err(|e| format!("speaker ONNX type inference failed: {e}"))?
            .into_decluttered()
            .map_err(|e| format!("speaker ONNX declutter failed: {e}"))?
            .into_optimized()
            .map_err(|e| format!("speaker ONNX optimize failed: {e}"))?
            .into_runnable()
            .map_err(|e| format!("speaker ONNX runnable failed: {e}"))?;

        eprintln!(
            "[speaker] loaded {} in {} ms",
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("speaker.onnx"),
            t0.elapsed().as_millis()
        );

        Ok(Self {
            plan,
            fbank: KaldiFbank80::new(),
        })
    }

    /// Extracts a 256-D L2-normalized speaker embedding vector from 16 kHz mono f32 PCM.
    pub fn embed(&self, pcm: &[f32]) -> Result<Vec<f32>, String> {
        let (feats, frames) = self.fbank.extract_cmn(pcm);
        if frames < 16 {
            return Err("audio segment too short for speaker embedding".to_string());
        }

        let tensor = Tensor::from_shape(&[1, frames, 80], &feats)
            .map_err(|e| format!("failed building fbank tensor: {e}"))?;

        let outputs = self
            .plan
            .run(tvec!(tensor.into()))
            .map_err(|e| format!("speaker model inference failed: {e}"))?;

        let view = outputs[0]
            .to_array_view::<f32>()
            .map_err(|e| format!("speaker embedding output cast failed: {e}"))?;

        let mut emb: Vec<f32> = view.iter().copied().collect();
        l2_normalize(&mut emb);
        Ok(emb)
    }
}

#[derive(Debug, Clone)]
struct SpeakerCluster {
    label: String,
    prototypes: Vec<Vec<f32>>,
    count: usize,
    is_enrolled: bool,
}

/// Online voiceprint clusterer that first matches saved named multi-prototype voiceprints
/// (`Alice`, `Bob`, ...) by max cosine similarity, and falls back to anonymous clustering
/// (`Speaker 1`, `Speaker 2`, ...) for unknown voices.
pub struct SpeakerTracker {
    clusters: Vec<SpeakerCluster>,
    threshold: f32,
    max_speakers: usize,
    next_anon_index: usize,
    last_label: Option<String>,
}

impl SpeakerTracker {
    pub fn new(threshold: f32, max_speakers: usize, start_index: usize) -> Self {
        Self::with_profiles(threshold, max_speakers, start_index, &[])
    }

    pub fn with_profiles(
        threshold: f32,
        max_speakers: usize,
        start_index: usize,
        profiles: &[VoiceProfile],
    ) -> Self {
        let clusters = profiles
            .iter()
            .filter_map(|p| {
                let protos: Vec<Vec<f32>> =
                    p.prototypes().into_iter().map(|s| s.to_vec()).collect();
                if protos.is_empty() {
                    None
                } else {
                    Some(SpeakerCluster {
                        label: p.name.clone(),
                        prototypes: protos,
                        count: p.samples_count.max(1),
                        is_enrolled: true,
                    })
                }
            })
            .collect();

        Self {
            clusters,
            threshold: threshold.clamp(0.2, 0.9),
            max_speakers: max_speakers.clamp(1, 20),
            next_anon_index: start_index.max(1),
            last_label: None,
        }
    }

    /// Exports finalized anonymous cluster centroids (`Speaker 1` -> embedding) so a user's
    /// 1-click Rename (`Speaker 1` -> `Alice`) can teach the device that room's voiceprint.
    pub fn export_anonymous_embeddings(&self) -> BTreeMap<String, Vec<f32>> {
        let mut out = BTreeMap::new();
        for c in &self.clusters {
            if !c.is_enrolled
                && let Some(first) = c.prototypes.first()
                && !first.is_empty()
            {
                out.insert(c.label.clone(), first.clone());
            }
        }
        out
    }

    pub fn identify(&mut self, model: &SpeakerModel, pcm: &[f32]) -> String {
        const MIN_SAMPLES: usize = (tinyasr::SAMPLE_RATE as usize) * 30 / 100;
        if pcm.len() < MIN_SAMPLES {
            if let Some(ref prev) = self.last_label {
                return prev.clone();
            }
            let first = format!("Speaker {}", self.next_anon_index);
            self.last_label = Some(first.clone());
            return first;
        }

        let Ok(emb) = model.embed(pcm) else {
            return self
                .last_label
                .clone()
                .unwrap_or_else(|| format!("Speaker {}", self.next_anon_index));
        };

        let mut best_idx: Option<usize> = None;
        let mut best_sim: f32 = -1.0;
        for (i, c) in self.clusters.iter().enumerate() {
            for proto in &c.prototypes {
                if proto.len() != emb.len() {
                    continue;
                }
                let sim = cosine_sim(&emb, proto);
                if sim > best_sim {
                    best_sim = sim;
                    best_idx = Some(i);
                }
            }
        }

        let anon_count = self.clusters.iter().filter(|c| !c.is_enrolled).count();

        let label = if let Some(idx) = best_idx && best_sim >= self.threshold {
            let c = &mut self.clusters[idx];
            // Adapt anonymous clusters online; keep enrolled voiceprints stable during meetings!
            if !c.is_enrolled
                && let Some(centroid) = c.prototypes.first_mut()
            {
                let w = (c.count.min(12)) as f32;
                for (a, &b) in centroid.iter_mut().zip(emb.iter()) {
                    *a = (*a * w + b) / (w + 1.0);
                }
                l2_normalize(centroid);
                c.count += 1;
            }
            c.label.clone()
        } else if anon_count >= self.max_speakers {
            // Never force an unknown voice onto an enrolled person once max_speakers is reached.
            "Unknown speaker".to_string()
        } else {
            let num = self.next_anon_index;
            self.next_anon_index += 1;
            let label = format!("Speaker {num}");
            self.clusters.push(SpeakerCluster {
                label: label.clone(),
                prototypes: vec![emb],
                count: 1,
                is_enrolled: false,
            });
            label
        };

        self.last_label = Some(label.clone());
        label
    }
}

pub fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// A finalized speaker turn OR timestamped meeting bookmark.
#[derive(Debug, Clone)]
pub struct SpeakerTurn {
    pub speaker: String,
    #[allow(dead_code)]
    pub lang: String,
    pub text: String,
    pub start_secs: f32,
    pub is_bookmark: bool,
}

/// Formats `MM:SS` timestamp for meeting bookmarks.
pub fn format_mmss(secs: f32) -> String {
    let total = secs.max(0.0) as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}

/// Formats speaker turns and bookmarks cleanly into Markdown, merging adjacent turns by the same speaker.
pub fn format_turns(turns: &[SpeakerTurn]) -> String {
    format_turns_with_attachments(turns, &[])
}

/// Formats speaker turns, bookmarks, and chronological meeting attachments cleanly into Markdown,
/// merging adjacent spoken turns by the same speaker while placing each attachment at its exact
/// meeting-relative timestamp.
pub fn format_turns_with_attachments(
    turns: &[SpeakerTurn],
    attachments: &[crate::attachments::MeetingAttachment],
) -> String {
    enum Item<'a> {
        Turn(&'a SpeakerTurn, usize),
        Attachment(&'a crate::attachments::MeetingAttachment, usize),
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

    enum Block {
        Speech { speaker: String, parts: Vec<String> },
        Bookmark { ts: String, note: String },
        Attachment(String),
    }

    let mut blocks: Vec<Block> = Vec::new();
    for item in timeline {
        match item {
            Item::Attachment(att, _) => {
                blocks.push(Block::Attachment(
                    crate::attachments::format_attachment_markdown(att),
                ));
            }
            Item::Turn(t, _) => {
                let trimmed = t.text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if t.is_bookmark {
                    blocks.push(Block::Bookmark {
                        ts: format_mmss(t.start_secs),
                        note: trimmed.to_string(),
                    });
                    continue;
                }
                if let Some(Block::Speech { speaker, parts }) = blocks.last_mut()
                    && speaker == &t.speaker
                {
                    parts.push(trimmed.to_string());
                } else {
                    blocks.push(Block::Speech {
                        speaker: t.speaker.clone(),
                        parts: vec![trimmed.to_string()],
                    });
                }
            }
        }
    }

    blocks
        .into_iter()
        .map(|b| match b {
            Block::Speech { speaker, parts } => {
                if speaker.is_empty() {
                    parts.join(" ")
                } else {
                    format!("**{speaker}:** {}", parts.join(" "))
                }
            }
            Block::Bookmark { ts, note } => format!("> ★ [{ts}] {note}"),
            Block::Attachment(md) => md,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Renames `**{from}:**` -> `**{to}:**` throughout a Markdown transcript.
pub fn rename_speaker_in_text(text: &str, from: &str, to: &str) -> String {
    let old_tag = format!("**{}:**", from.trim());
    let new_tag = format!("**{}:**", to.trim());
    text.replace(&old_tag, &new_tag)
}

/// Kaldi-compatible 80-mel log filterbank extractor with per-utterance CMN for WeSpeaker/CAM++.
struct KaldiFbank80 {
    window: [f32; 400],
    mel_bins: Vec<(usize, Vec<f32>)>,
    twiddles: Vec<(f32, f32)>,
}

impl KaldiFbank80 {
    fn new() -> Self {
        const LEN: usize = 400;
        const FFT: usize = 512;
        const BINS: usize = 80;

        let mut window = [0.0f32; LEN];
        for (i, slot) in window.iter_mut().enumerate() {
            let hann =
                0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (LEN - 1) as f64).cos();
            *slot = hann.powf(0.85) as f32;
        }

        let mel = |f: f64| 1127.0 * (1.0 + f / 700.0).ln();
        let (lo, hi) = (mel(20.0), mel(7600.0));
        let delta = (hi - lo) / (BINS + 1) as f64;
        let mut mel_bins = Vec::with_capacity(BINS);
        for b in 0..BINS {
            let (l, c, r) = (
                lo + b as f64 * delta,
                lo + (b + 1) as f64 * delta,
                lo + (b + 2) as f64 * delta,
            );
            let mut first = usize::MAX;
            let mut weights = Vec::new();
            for i in 0..(FFT / 2) {
                let m = mel(i as f64 * 16000.0 / FFT as f64);
                if m > l && m < r {
                    if first == usize::MAX {
                        first = i;
                    }
                    let w = if m <= c {
                        (m - l) / (c - l)
                    } else {
                        (r - m) / (r - c)
                    };
                    weights.push(w as f32);
                }
            }
            mel_bins.push((first, weights));
        }

        let twiddles = (0..(FFT / 2))
            .map(|k| {
                let a = -2.0 * PI * k as f32 / FFT as f32;
                (a.cos(), a.sin())
            })
            .collect();

        Self {
            window,
            mel_bins,
            twiddles,
        }
    }

    fn extract_cmn(&self, pcm: &[f32]) -> (Vec<f32>, usize) {
        const LEN: usize = 400;
        const SHIFT: usize = 160;
        const FFT: usize = 512;
        const BINS: usize = 80;

        if pcm.len() < LEN {
            return (Vec::new(), 0);
        }
        let frames = (pcm.len() - LEN) / SHIFT + 1;
        let mut out = vec![0.0f32; frames * BINS];
        let mut means = [0.0f64; BINS];
        let mut re = [0.0f32; FFT];
        let mut im = [0.0f32; FFT];

        for t in 0..frames {
            let start = t * SHIFT;
            let slice = &pcm[start..start + LEN];
            let dc = slice.iter().copied().sum::<f32>() / LEN as f32;

            re.fill(0.0);
            im.fill(0.0);
            let mut prev = slice[0] - dc;
            re[0] = (prev - 0.97 * prev) * self.window[0];
            for i in 1..LEN {
                let cur = slice[i] - dc;
                re[i] = (cur - 0.97 * prev) * self.window[i];
                prev = cur;
            }

            fft512(&mut re, &mut im, &self.twiddles);

            let row = &mut out[t * BINS..(t + 1) * BINS];
            for (b, (first, weights)) in self.mel_bins.iter().enumerate() {
                if *first == usize::MAX {
                    continue;
                }
                let mut energy = 0.0f32;
                for (k, &w) in weights.iter().enumerate() {
                    let idx = *first + k;
                    energy += (re[idx] * re[idx] + im[idx] * im[idx]) * w;
                }
                let val = energy.max(1.1920929e-7).ln();
                row[b] = val;
                means[b] += val as f64;
            }
        }

        let inv_t = 1.0 / frames as f64;
        for b in 0..BINS {
            let m = (means[b] * inv_t) as f32;
            for t in 0..frames {
                out[t * BINS + b] -= m;
            }
        }

        (out, frames)
    }
}

fn fft512(re: &mut [f32; 512], im: &mut [f32; 512], tw: &[(f32, f32)]) {
    let n = 512usize;
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let step = n / len;
        let mut i = 0;
        while i < n {
            for k in 0..half {
                let (wr, wi) = tw[k * step];
                let u_r = re[i + k];
                let u_i = im[i + k];
                let v_r = re[i + k + half] * wr - im[i + k + half] * wi;
                let v_i = re[i + k + half] * wi + im[i + k + half] * wr;
                re[i + k] = u_r + v_r;
                im[i + k] = u_i + v_i;
                re[i + k + half] = u_r - v_r;
                im[i + k + half] = u_i - v_i;
            }
            i += len;
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_merges_bookmarks_and_renames_speakers() {
        let turns = vec![
            SpeakerTurn { speaker: "You".into(), lang: "fi".into(), text: "Moi.".into(), start_secs: 0.0, is_bookmark: false },
            SpeakerTurn { speaker: "You".into(), lang: "fi".into(), text: "Mitä kuuluu?".into(), start_secs: 1.0, is_bookmark: false },
            SpeakerTurn { speaker: "".into(), lang: "".into(), text: "Action item".into(), start_secs: 65.0, is_bookmark: true },
            SpeakerTurn { speaker: "Speaker 2".into(), lang: "fi".into(), text: "Hyvää kiitos!".into(), start_secs: 66.0, is_bookmark: false },
        ];
        let md = format_turns(&turns);
        assert_eq!(
            md,
            "**You:** Moi. Mitä kuuluu?\n\n> ★ [01:05] Action item\n\n**Speaker 2:** Hyvää kiitos!"
        );
        let renamed = rename_speaker_in_text(&md, "Speaker 2", "Matti");
        assert!(renamed.contains("**Matti:** Hyvää kiitos!"));
    }

    #[test]
    fn wespeaker_separates_distinct_voices_if_model_present() {
        let model_path = std::path::Path::new("../../models/speaker_wespeaker.onnx");
        let wav_l = std::path::Path::new("/usr/share/sounds/alsa/Front_Left.wav");
        let wav_r = std::path::Path::new("/usr/share/sounds/alsa/Front_Right.wav");
        if !model_path.exists() || !wav_l.exists() || !wav_r.exists() {
            return;
        }
        let m = SpeakerModel::load(model_path).unwrap();
        let a = crate::wav::read_wav_16k_mono(wav_l).unwrap();
        let b = crate::wav::read_wav_16k_mono(wav_r).unwrap();
        let c = tinyasr::lid::resample(&b, 16000, 24000);
        let ea = m.embed(&a).unwrap();
        let eb = m.embed(&b).unwrap();
        let ec = m.embed(&c).unwrap();
        let sim_same = cosine_sim(&ea, &eb);
        let sim_diff = cosine_sim(&ea, &ec);
        assert!(sim_same > sim_diff + 0.15, "expected same ({sim_same}) > diff ({sim_diff})");
    }

    #[test]
    fn multi_prototype_voice_profiles_migrate_and_match_distinct_rooms() {
        // Legacy single-embedding profile migrates cleanly.
        let mut legacy = VoiceProfile {
            name: "Alice".into(),
            embedding: vec![1.0, 0.0, 0.0, 0.0],
            embeddings: Vec::new(),
            samples_count: 1,
        };
        legacy.normalize_layout();
        assert!(legacy.embedding.is_empty());
        assert_eq!(legacy.embeddings.len(), 1);

        let mut voices = vec![legacy];
        // Distinct acoustic room (orthogonal vector) adds a second prototype instead of muddying the first.
        upsert_voice(&mut voices, "Alice", vec![0.0, 1.0, 0.0, 0.0]);
        assert_eq!(voices[0].prototypes().len(), 2);
        assert_eq!(voices[0].samples_count, 2);
        assert!(voices[0].max_similarity(&[1.0, 0.0, 0.0, 0.0]).unwrap() > 0.99);
        assert!(voices[0].max_similarity(&[0.0, 1.0, 0.0, 0.0]).unwrap() > 0.99);

        // Very close sample refines closest prototype without wasting a slot.
        upsert_voice(&mut voices, "Alice", vec![0.99, 0.05, 0.0, 0.0]);
        assert_eq!(voices[0].prototypes().len(), 2);
        assert_eq!(voices[0].samples_count, 3);
    }

    #[test]
    fn corrupt_voices_json_is_quarantined_not_wiped() {
        let tmp = std::env::temp_dir().join(format!("td-corrupt-voices-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("voices.json");
        fs::write(&path, "{not valid json!!!").unwrap();

        let out = load_voices_checked(&path);
        assert!(out.voices.is_empty());
        assert!(out.error.is_some());
        assert!(!out.save_blocked);
        assert!(!path.exists(), "corrupt file should be moved aside");
        let backups: Vec<_> = fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1);

        // Invalid UTF-8 bytes must also be quarantined (never treated as empty without quarantine).
        fs::write(&path, [0xffu8, 0xfe, 0x80, 0x00]).unwrap();
        let utf8_out = load_voices_checked(&path);
        assert!(utf8_out.voices.is_empty());
        assert!(utf8_out.error.as_deref().unwrap_or("").contains("UTF-8"));
        assert!(!path.exists(), "invalid UTF-8 file must be quarantined");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn voices_export_import_roundtrip_accepts_multi_prototype_and_legacy_and_rejects_bad() {
        let mut voices: Vec<VoiceProfile> = Vec::new();
        let mut v1 = vec![0.0f32; 256];
        v1[0] = 1.0;
        let mut v2 = vec![0.0f32; 256];
        v2[1] = 1.0;
        upsert_voice(&mut voices, "Alice", v1.clone());
        upsert_voice(&mut voices, "Alice", v2);
        let exported = serde_json::to_string_pretty(&voices).unwrap();
        // Current format uses "embeddings" (NOT "prototypes").
        assert!(exported.contains("\"embeddings\""));

        let imported = validate_voices_json(exported.as_bytes()).expect("valid export must import");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "Alice");
        assert_eq!(imported[0].embeddings.len(), 2);

        // Legacy single-vector "embedding" format also imports cleanly.
        let legacy = serde_json::json!([{
            "name": "Bob",
            "embedding": v1,
            "samples_count": 1
        }])
        .to_string();
        let legacy_imp = validate_voices_json(legacy.as_bytes()).expect("legacy format must import");
        assert_eq!(legacy_imp.len(), 1);
        assert_eq!(legacy_imp[0].embeddings.len(), 1);

        // Reject invalid UTF-8, empty array, missing vectors, and NaN/bad lengths.
        assert!(validate_voices_json(&[0xff, 0xfe]).is_err());
        assert!(validate_voices_json(b"[]").is_err());
        assert!(validate_voices_json(br#"[{"name":"A","embeddings":[[1.0,2.0]],"samples_count":1}]"#).is_err());
    }
}
