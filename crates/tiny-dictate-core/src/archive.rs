use crate::config::Config;
use crate::protocol::HistoryEntry;
use crate::speaker::{format_mmss, rename_speaker_in_text};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static UID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Generates a cross-restart unique entry identifier (ms timestamp + monotonic counter + random hex)
/// so daily archive markers never collide after restarts or history clears.
pub fn generate_entry_uid() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = UID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rnd = [0u8; 6];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut rnd);
    } else {
        let pid = std::process::id() as u64;
        let mix = (ms as u64) ^ (pid << 16) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        rnd.copy_from_slice(&mix.to_le_bytes()[..6]);
    }
    format!(
        "{ms}-{seq}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        rnd[0], rnd[1], rnd[2], rnd[3], rnd[4], rnd[5]
    )
}

fn inprogress_marker_path(meeting_path: &Path) -> PathBuf {
    let mut os = meeting_path.as_os_str().to_os_string();
    os.push(".inprogress");
    PathBuf::from(os)
}

/// Best-effort fsync of a parent directory after file creation or atomic rename.
pub fn fsync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Incremental Markdown writer for live Meeting Mode recordings.
/// Flushes every committed turn and bookmark immediately to disk (periodic `sync_data`),
/// maintains an explicit `.inprogress` marker while active so startup recovery only imports
/// genuinely interrupted meetings, preserves the start timestamp, and atomically rewrites
/// via temp + fsync + rename + dir-fsync on Stop.
pub struct LiveMeetingWriter {
    path: PathBuf,
    marker_path: PathBuf,
    file: File,
    started_date: String,
    started_time: String,
    wrote_any: bool,
    turns_since_sync: usize,
    last_speaker: Option<String>,
}

impl LiveMeetingWriter {
    /// Opens an incremental crash-resilient meeting file in `cfg.archive_dir()`.
    /// Always saves meetings to a file even when `cfg.archive.enabled` (regular dictation
    /// autosave) is turned off so Meeting Mode recordings are never silently lost.
    pub fn open(cfg: &Config) -> Result<Option<Self>, String> {
        let dir = cfg.archive_dir();
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create archive dir {}: {e}", dir.display()))?;

        let (date_str, time_str) = local_date_time();
        let time_slug = time_str.replace(':', "-");
        let mut path = dir.join(format!("{date_str}_{time_slug}_meeting.md"));
        if path.exists() {
            let mut n = 2usize;
            while dir
                .join(format!("{date_str}_{time_slug}_meeting_{n}.md"))
                .exists()
            {
                n += 1;
            }
            path = dir.join(format!("{date_str}_{time_slug}_meeting_{n}.md"));
        }

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("failed to create live meeting file {}: {e}", path.display()))?;

        writeln!(file, "# Meeting — {date_str} {time_str}\n")
            .map_err(|e| format!("failed writing meeting header: {e}"))?;
        file.flush()
            .map_err(|e| format!("failed flushing meeting header: {e}"))?;
        let _ = file.sync_data();

        // Write an explicit in-progress marker so crash recovery imports ONLY interrupted meetings.
        let marker_path = inprogress_marker_path(&path);
        let started_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let _ = atomic_write_file(&marker_path, &format!("{started_ms}\n"));

        Ok(Some(Self {
            path,
            marker_path,
            file,
            started_date: date_str,
            started_time: time_str,
            wrote_any: false,
            turns_since_sync: 0,
            last_speaker: None,
        }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn attachments_dir(&self) -> PathBuf {
        crate::attachments::attachments_dir_for_meeting(&self.path)
    }

    pub fn append_attachment(
        &mut self,
        att: &crate::attachments::MeetingAttachment,
    ) -> Result<(), String> {
        let prefix = if self.wrote_any { "\n\n" } else { "" };
        let block = crate::attachments::format_attachment_markdown(att);
        write!(self.file, "{prefix}{block}")
            .and_then(|()| self.file.flush())
            .map_err(|e| format!("failed writing live meeting attachment: {e}"))?;
        let _ = self.file.sync_data();
        self.wrote_any = true;
        self.turns_since_sync = 0;
        self.last_speaker = None;
        Ok(())
    }

    pub fn append_turn(&mut self, speaker: &str, text: &str) -> Result<(), String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let res = if self.last_speaker.as_deref() == Some(speaker) && !speaker.is_empty() {
            write!(self.file, " {trimmed}")
        } else {
            let prefix = if self.wrote_any { "\n\n" } else { "" };
            if speaker.is_empty() {
                write!(self.file, "{prefix}{trimmed}")
            } else {
                write!(self.file, "{prefix}**{speaker}:** {trimmed}")
            }
        };
        res.and_then(|()| self.file.flush())
            .map_err(|e| format!("failed writing live meeting turn: {e}"))?;
        self.wrote_any = true;
        self.last_speaker = Some(speaker.to_string());
        self.turns_since_sync += 1;
        if self.turns_since_sync >= 5 {
            let _ = self.file.sync_data();
            self.turns_since_sync = 0;
        }
        Ok(())
    }

    pub fn append_bookmark(&mut self, timestamp_secs: f32, note: &str) -> Result<(), String> {
        let trimmed = note.trim();
        let label = if trimmed.is_empty() { "Highlight" } else { trimmed };
        let prefix = if self.wrote_any { "\n\n" } else { "" };
        let ts = format_mmss(timestamp_secs);
        write!(self.file, "{prefix}> ★ [{ts}] {label}")
            .and_then(|()| self.file.flush())
            .map_err(|e| format!("failed writing live meeting bookmark: {e}"))?;
        let _ = self.file.sync_data();
        self.wrote_any = true;
        self.turns_since_sync = 0;
        self.last_speaker = None;
        Ok(())
    }

    /// Explicitly discards and deletes the live meeting file, its in-progress marker, and
    /// any archived attachment copies inside `<stem>_attachments/` (user Cancel).
    pub fn discard(self) {
        let path = self.path;
        let marker = self.marker_path;
        let att_dir = crate::attachments::attachments_dir_for_meeting(&path);
        drop(self.file);
        let _ = fs::remove_file(&marker);
        let _ = fs::remove_file(&path);
        if att_dir.exists() {
            let _ = fs::remove_dir_all(&att_dir);
        }
        if let Some(parent) = path.parent() {
            fsync_dir(parent);
        }
    }

    /// Finishes the file cleanly, deleting it only if no speech or bookmarks were ever written,
    /// and always removing the `.inprogress` marker.
    pub fn finish(mut self) -> Option<PathBuf> {
        let _ = fs::remove_file(&self.marker_path);
        if !self.wrote_any {
            drop(self.file);
            let _ = fs::remove_file(&self.path);
            if let Some(parent) = self.path.parent() {
                fsync_dir(parent);
            }
            return None;
        }
        let _ = writeln!(self.file);
        let _ = self.file.flush();
        let _ = self.file.sync_all();
        if let Some(parent) = self.path.parent() {
            fsync_dir(parent);
        }
        Some(self.path)
    }

    /// Atomically rewrites the live meeting file (temp + fsync + rename + dir-fsync) with final
    /// merged/sorted Markdown on Stop, preserving the original meeting start time and removing
    /// the `.inprogress` marker once finalized. Keeps the live file intact if the rewrite fails.
    pub fn finalize_with_text(self, final_text: &str) -> Result<Option<PathBuf>, String> {
        if final_text.trim().is_empty() {
            return Ok(self.finish());
        }
        let path = self.path.clone();
        let marker = self.marker_path.clone();
        let started_date = self.started_date;
        let started_time = self.started_time;
        let _ = self.file.sync_all();
        drop(self.file);

        let body = format!(
            "# Meeting — {started_date} {started_time}\n\n{}\n",
            final_text.trim()
        );
        let res = atomic_write_file(&path, &body);
        // Remove marker regardless: if rename failed, caller still records the kept live file in history.
        let _ = fs::remove_file(&marker);
        if let Some(parent) = path.parent() {
            fsync_dir(parent);
        }
        res?;
        Ok(Some(path))
    }
}

/// Atomically writes `content` to `dest` via a unique temp file in the same directory + `sync_all`
/// + `rename` + parent directory `sync_all`.
pub fn atomic_write_file(dest: &Path, content: &str) -> Result<(), String> {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive.md");
    let pid = std::process::id();
    let seq = UID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{file_name}.tmp.{pid}.{nanos}.{seq}"));
    let res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp)
            .map_err(|e| format!("failed creating temp file {}: {e}", tmp.display()))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("failed writing temp file {}: {e}", tmp.display()))?;
        f.flush()
            .map_err(|e| format!("failed flushing temp file {}: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("failed fsyncing temp file {}: {e}", tmp.display()))?;
        drop(f);
        fs::rename(&tmp, dest)
            .map_err(|e| format!("failed renaming temp file into {}: {e}", dest.display()))?;
        fsync_dir(parent);
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Saves a finalized dictation into the configured Markdown archive directory.
pub fn save_entry(cfg: &Config, entry: &HistoryEntry) -> Result<Option<PathBuf>, String> {
    if !cfg.archive.enabled {
        return Ok(None);
    }
    if entry.text.chars().count() < cfg.archive.min_chars {
        return Ok(None);
    }

    let dir = cfg.archive_dir();
    fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create archive dir {}: {e}", dir.display()))?;

    let (date_str, time_str) = local_date_time();
    let layout = cfg.archive.layout.trim().to_ascii_lowercase();
    let marker_key = entry
        .entry_uid
        .clone()
        .unwrap_or_else(|| entry.id.to_string());

    let path = if layout == "per_entry" {
        let time_slug = time_str.replace(':', "-");
        let lang_slug = sanitize_slug(&entry.lang);
        let mut candidate = dir.join(format!("{date_str}_{time_slug}_{lang_slug}.md"));
        if candidate.exists() {
            candidate = dir.join(format!(
                "{date_str}_{time_slug}_{lang_slug}_{}.md",
                entry.id
            ));
        }
        let body = format!(
            "---\n\
             date: {date_str} {time_str}\n\
             lang: {}\n\
             duration_secs: {:.1}\n\
             decode_ms: {}\n\
             id: {}\n\
             uid: {}\n\
             ---\n\n\
             {}\n",
            entry.lang, entry.duration_secs, entry.decode_ms, entry.id, marker_key, entry.text
        );
        atomic_write_file(&candidate, &body)?;
        candidate
    } else {
        let daily_path = dir.join(format!("{date_str}.md"));
        let is_new = !daily_path.exists();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&daily_path)
            .map_err(|e| format!("failed to open archive {}: {e}", daily_path.display()))?;

        if is_new {
            writeln!(f, "# Dictations — {date_str}\n")
                .map_err(|e| format!("failed writing archive header: {e}"))?;
        }
        let conf_str = entry
            .confidence
            .map(|c| format!(" · {:.0}%", c * 100.0))
            .unwrap_or_default();
        writeln!(
            f,
            "## {time_str} [{}]{conf_str}\n<!-- tiny-dictate-entry:{} -->\n\n{}\n",
            entry.lang.to_ascii_uppercase(),
            marker_key,
            entry.text
        )
        .map_err(|e| format!("failed appending to archive: {e}"))?;
        let _ = f.sync_data();
        if is_new {
            fsync_dir(&dir);
        }
        daily_path
    };

    Ok(Some(path))
}

/// Renames `**{from}:**` -> `**{to}:**` inside an archived Markdown file atomically.
/// For daily files (`# Dictations — ...`), scopes the rename strictly to the unique section
/// identified by `entry_uid` (or legacy `entry_id` when unique). If a marker occurs more than
/// once or is missing, requires an exact unique match of `old_entry_text`; otherwise returns
/// an error rather than modifying the wrong entry or silently succeeding.
pub fn rename_speaker_in_file_scoped(
    path: &Path,
    entry_uid: Option<&str>,
    entry_id: u64,
    old_entry_text: &str,
    from: &str,
    to: &str,
) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("archive file not found: {}", path.display()));
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;

    let is_daily = raw.starts_with("# Dictations — ");
    let updated = if !is_daily {
        let rep = rename_speaker_in_text(&raw, from, to);
        if rep == raw {
            return Err(format!(
                "speaker '{from}' not found in {}",
                path.display()
            ));
        }
        rep
    } else {
        let uid_marker = entry_uid
            .filter(|s| !s.trim().is_empty())
            .map(|u| format!("<!-- tiny-dictate-entry:{u} -->"));
        let id_marker = format!("<!-- tiny-dictate-entry:{entry_id} -->");

        let chosen_marker = if let Some(ref m) = uid_marker
            && raw.contains(m.as_str())
        {
            Some(m.as_str())
        } else if raw.contains(id_marker.as_str()) {
            Some(id_marker.as_str())
        } else {
            None
        };

        if let Some(marker) = chosen_marker {
            let count = raw.matches(marker).count();
            if count == 1 {
                let m_pos = raw.find(marker).unwrap();
                let section_start = m_pos + marker.len();
                let section_end = raw[section_start..]
                    .find("\n## ")
                    .map(|rel| section_start + rel)
                    .unwrap_or(raw.len());
                let replaced = rename_speaker_in_text(&raw[section_start..section_end], from, to);
                if replaced == raw[section_start..section_end] {
                    return Err(format!(
                        "speaker '{from}' not found in target section of {}",
                        path.display()
                    ));
                }
                format!("{}{}{}", &raw[..section_start], replaced, &raw[section_end..])
            } else {
                // Duplicate legacy markers: only rename if exact old entry text matches uniquely once.
                if !old_entry_text.trim().is_empty() && raw.matches(old_entry_text).count() == 1 {
                    let new_entry_text = rename_speaker_in_text(old_entry_text, from, to);
                    if new_entry_text == old_entry_text {
                        return Err(format!(
                            "speaker '{from}' not found in entry text for {}",
                            path.display()
                        ));
                    }
                    raw.replacen(old_entry_text, &new_entry_text, 1)
                } else {
                    return Err(format!(
                        "ambiguous duplicate entry marker in {} — refusing to rename wrong section",
                        path.display()
                    ));
                }
            }
        } else if !old_entry_text.trim().is_empty() && raw.matches(old_entry_text).count() == 1 {
            let new_entry_text = rename_speaker_in_text(old_entry_text, from, to);
            if new_entry_text == old_entry_text {
                return Err(format!(
                    "speaker '{from}' not found in entry text for {}",
                    path.display()
                ));
            }
            raw.replacen(old_entry_text, &new_entry_text, 1)
        } else {
            return Err(format!(
                "could not locate unique entry section in {} for rename",
                path.display()
            ));
        }
    };

    atomic_write_file(path, &updated)
}

/// Renames `**{from}:**` -> `**{to}:**` inside a single-meeting archived Markdown file atomically.
pub fn rename_speaker_in_file(path: &Path, from: &str, to: &str) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("archive file not found: {}", path.display()));
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let updated = rename_speaker_in_text(&raw, from, to);
    if updated == raw {
        return Err(format!("speaker '{from}' not found in {}", path.display()));
    }
    atomic_write_file(path, &updated)
}

/// Saves AI-cleaned Markdown alongside the original archive file as `<stem>_cleaned.md`,
/// never overwriting an existing cleaned/comparison file (`_2.md`, `_3.md`, ...).
pub fn save_cleaned_markdown(
    raw_archive_file: Option<&str>,
    archive_dir: &Path,
    id: u64,
    cleaned_text: &str,
) -> Result<PathBuf, String> {
    save_cleaned_markdown_labeled(raw_archive_file, archive_dir, id, "", cleaned_text)
}

/// Saves AI-cleaned or comparison Markdown alongside the original archive file with an optional
/// label suffix (e.g. `compare` -> `<stem>_compare.md`, `gemma` -> `<stem>_cleaned_gemma.md`),
/// automatically choosing `_2`, `_3`, ... so previous results are never overwritten.
pub fn save_cleaned_markdown_labeled(
    raw_archive_file: Option<&str>,
    archive_dir: &Path,
    id: u64,
    label: &str,
    cleaned_text: &str,
) -> Result<PathBuf, String> {
    save_cleaned_markdown_for_entry(raw_archive_file, archive_dir, id, None, label, cleaned_text)
}

/// Like `save_cleaned_markdown_labeled`, embedding the entry's UID (or numeric `id` if missing)
/// into the filename for both:
/// - Daily layout files (`YYYY-MM-DD.md`, no `_` in stem) -> `2026-12-31_<uid>_cleaned_<label>.md`
/// - Unarchived dictations (`raw_archive_file == None`, Autosave off) -> `2026-12-31_14-20-00_<uid>_cleaned_<label>.md`
///
/// Meetings and per-entry files keep their existing `<stem>_<suffix>.md` names unchanged.
pub fn save_cleaned_markdown_for_entry(
    raw_archive_file: Option<&str>,
    archive_dir: &Path,
    id: u64,
    entry_uid: Option<&str>,
    label: &str,
    cleaned_text: &str,
) -> Result<PathBuf, String> {
    fs::create_dir_all(archive_dir)
        .map_err(|e| format!("failed to create archive dir {}: {e}", archive_dir.display()))?;

    let slug = crate::ai::variant_file_slug(label);
    let suffix = if slug == "compare" {
        "compare".to_string()
    } else if slug.is_empty() {
        "cleaned".to_string()
    } else {
        format!("cleaned_{slug}")
    };

    let (parent, base_stem) = if let Some(raw) = raw_archive_file {
        let p = Path::new(raw);
        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("transcript");
        let base_stem = if !stem.contains('_') {
            let entry_key = daily_entry_file_key(entry_uid, id);
            format!("{stem}_{entry_key}_{suffix}")
        } else {
            format!("{stem}_{suffix}")
        };
        (p.parent().unwrap_or(archive_dir).to_path_buf(), base_stem)
    } else {
        let (date_str, time_str) = local_date_time();
        let time_slug = time_str.replace(':', "-");
        let entry_key = daily_entry_file_key(entry_uid, id);
        (
            archive_dir.to_path_buf(),
            format!("{date_str}_{time_slug}_{entry_key}_{suffix}"),
        )
    };

    let mut dest = parent.join(format!("{base_stem}.md"));
    if dest.exists() {
        let mut n = 2usize;
        loop {
            let candidate = parent.join(format!("{base_stem}_{n}.md"));
            if !candidate.exists() {
                dest = candidate;
                break;
            }
            n += 1;
        }
    }

    atomic_write_file(&dest, &format!("{}\n", cleaned_text.trim()))
        .map_err(|e| format!("failed writing cleaned markdown {}: {e}", dest.display()))?;
    Ok(dest)
}

fn is_meeting_filename(name: &str) -> bool {
    if !name.ends_with(".md") || name.contains("_cleaned") || name.contains("_compare") {
        return false;
    }
    let stem = &name[..name.len() - 3];
    if stem.ends_with("_meeting") {
        return true;
    }
    if let Some((_, suffix)) = stem.rsplit_once("_meeting_") {
        return !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Scans `archive_dir` on startup ONLY for genuinely interrupted meetings (those with an
/// explicit `*.md.inprogress` marker created by `LiveMeetingWriter::open` and not yet closed).
/// Finished, cleared, or evicted meetings are never resurrected.
/// Inserts recovered entries chronologically by their start timestamp so newer real entries
/// in `history` are never evicted by older recovered meetings.
pub fn recover_orphan_meetings(
    archive_dir: &Path,
    history: &mut VecDeque<HistoryEntry>,
    next_id: &mut u64,
    limit: usize,
) -> usize {
    if !archive_dir.exists() {
        return 0;
    }
    let known: std::collections::HashSet<String> = history
        .iter()
        .filter_map(|h| h.archive_file.clone())
        .collect();
    let Ok(rd) = fs::read_dir(archive_dir) else {
        return 0;
    };

    let mut candidates: Vec<(u64, PathBuf, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let marker_path = entry.path();
        let Some(marker_name) = marker_path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(base_name) = marker_name.strip_suffix(".inprogress") else {
            continue;
        };
        if !is_meeting_filename(base_name) {
            continue;
        }
        let meeting_path = archive_dir.join(base_name);
        if !meeting_path.exists() {
            let _ = fs::remove_file(&marker_path);
            continue;
        }
        // Start timestamp saved inside `.inprogress` marker (fallback to file mtime).
        let ts_ms = fs::read_to_string(&marker_path)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or_else(|| {
                meeting_path
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
            });
        candidates.push((ts_ms, meeting_path, marker_path));
    }
    candidates.sort_by_key(|(ts, _, _)| *ts);

    let mut imported = 0usize;
    for (ts_ms, meeting_path, marker_path) in candidates {
        let _ = fs::remove_file(&marker_path);
        let path_str = meeting_path.to_string_lossy().into_owned();
        if known.contains(&path_str) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&meeting_path) else {
            continue;
        };
        let body = if let Some(rest) = raw.strip_prefix("# Meeting") {
            rest.split_once("\n\n")
                .map(|(_, b)| b.trim())
                .unwrap_or("")
        } else {
            raw.trim()
        };
        if body.is_empty() {
            let _ = fs::remove_file(&meeting_path);
            continue;
        }

        let att_dir_path = crate::attachments::attachments_dir_for_meeting(&meeting_path);
        let recovered_attachments = crate::attachments::load_metadata(&att_dir_path).unwrap_or_default();
        let attachments_dir = if !recovered_attachments.is_empty() || att_dir_path.exists() {
            Some(att_dir_path.to_string_lossy().into_owned())
        } else {
            None
        };

        let id = *next_id;
        *next_id += 1;
        let recovered = HistoryEntry {
            id,
            entry_uid: Some(generate_entry_uid()),
            timestamp_ms: ts_ms,
            lang: "auto".to_string(),
            confidence: None,
            text: body.to_string(),
            duration_secs: 0.0,
            decode_ms: 0,
            starred: false,
            archive_file: Some(path_str),
            speaker_embeddings: Default::default(),
            learnable_speakers: Vec::new(),
            attachments_dir,
            attachments: recovered_attachments,
            last_ai_attachments_fingerprint: None,
        };

        // Insert in descending `timestamp_ms` order (newest first) so older recovered meetings
        // never push out newer real entries.
        let insert_pos = history
            .iter()
            .position(|existing| existing.timestamp_ms < recovered.timestamp_ms)
            .unwrap_or(history.len());
        history.insert(insert_pos, recovered);
        imported += 1;
    }

    if imported > 0 {
        fsync_dir(archive_dir);
    }

    if limit > 0 {
        while history.len() > limit {
            if let Some(idx) = history.iter().rposition(|e| !e.starred) {
                history.remove(idx);
            } else {
                break;
            }
        }
    }
    imported
}

fn split_line_spans(raw: &str) -> Vec<(usize, usize, &str)> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    for segment in raw.split_inclusive('\n') {
        let end = start + segment.len();
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        let trimmed = line.strip_suffix('\r').unwrap_or(line);
        spans.push((start, end, trimmed));
        start = end;
    }
    spans
}

fn is_daily_entry_heading(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("## ") else {
        return false;
    };
    let b = rest.as_bytes();
    b.len() >= 8
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5] == b':'
        && b[6].is_ascii_digit()
        && b[7].is_ascii_digit()
        && (b.len() == 8 || b[8].is_ascii_whitespace())
}

fn is_entry_marker(line: &str) -> bool {
    line.strip_prefix("<!-- tiny-dictate-entry:")
        .and_then(|rest| rest.strip_suffix(" -->"))
        .is_some_and(|id| !id.trim().is_empty())
}

/// Removes a single dictation entry's section from a Daily layout archive file (`YYYY-MM-DD.md`)
/// atomically, from its `## HH:MM:SS` heading (located via `<!-- tiny-dictate-entry:UID -->`) up
/// to the next entry's heading that is followed by such a marker, or EOF. Leaves every other entry
/// byte-identical. If the marker cannot be uniquely located, leaves the file untouched and returns
/// an error explaining that the text is still in the daily file.
pub fn remove_daily_entry_section(
    path: &Path,
    entry_uid: Option<&str>,
    entry_id: u64,
) -> Result<(), String> {
    let raw = fs::read_to_string(path).map_err(|e| {
        format!(
            "failed to read daily file {} ({e}); the text is still in the daily file",
            path.display()
        )
    })?;

    let target_marker = match entry_uid.map(str::trim).filter(|s| !s.is_empty()) {
        Some(uid) => format!("<!-- tiny-dictate-entry:{uid} -->"),
        None => format!("<!-- tiny-dictate-entry:{entry_id} -->"),
    };

    let lines = split_line_spans(&raw);
    let matches: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, _, text))| (*text == target_marker).then_some(idx))
        .collect();

    if matches.is_empty() {
        return Err(format!(
            "entry marker not found in {}; the text is still in the daily file",
            path.display()
        ));
    }
    if matches.len() > 1 {
        return Err(format!(
            "ambiguous duplicate entry marker in {}; the text is still in the daily file",
            path.display()
        ));
    }

    let marker_idx = matches[0];
    if marker_idx == 0 || !is_daily_entry_heading(lines[marker_idx - 1].2) {
        return Err(format!(
            "could not find the ## HH:MM:SS entry heading in {}; the text is still in the daily file",
            path.display()
        ));
    }

    let section_start = lines[marker_idx - 1].0;
    let section_end = ((marker_idx + 1)..lines.len())
        .find(|&i| {
            is_daily_entry_heading(lines[i].2)
                && i + 1 < lines.len()
                && is_entry_marker(lines[i + 1].2)
        })
        .map(|i| lines[i].0)
        .unwrap_or(raw.len());

    let updated = format!("{}{}", &raw[..section_start], &raw[section_end..]);
    atomic_write_file(path, &updated)
}

fn sanitize_entry_uid_key(entry_uid: Option<&str>) -> Option<String> {
    let uid = entry_uid.map(str::trim).filter(|s| !s.is_empty())?;
    let cleaned: String = uid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn daily_entry_file_key(entry_uid: Option<&str>, entry_id: u64) -> String {
    sanitize_entry_uid_key(entry_uid).unwrap_or_else(|| entry_id.to_string())
}

fn is_ai_copy_suffix(rest: &str) -> bool {
    rest == "cleaned.md"
        || rest == "compare.md"
        || (rest.ends_with(".md")
            && (rest.starts_with("cleaned_") || rest.starts_with("compare_")))
}

/// Strips a leading `YYYY-MM-DD_HH-MM-SS_` timestamp prefix from an archive filename.
fn strip_date_time_prefix(name: &str) -> Option<&str> {
    let b = name.as_bytes();
    if b.len() <= 20 {
        return None;
    }
    let d = |i: usize| b[i].is_ascii_digit();
    if d(0)
        && d(1)
        && d(2)
        && d(3)
        && b[4] == b'-'
        && d(5)
        && d(6)
        && b[7] == b'-'
        && d(8)
        && d(9)
        && b[10] == b'_'
        && d(11)
        && d(12)
        && b[13] == b'-'
        && d(14)
        && d(15)
        && b[16] == b'-'
        && d(17)
        && d(18)
        && b[19] == b'_'
    {
        Some(&name[20..])
    } else {
        None
    }
}

/// Matches an older pre-UID unarchived AI copy suffix (`<digits>_cleaned...` / `<digits>_compare...`).
fn is_legacy_unarchived_ai_copy(rest: &str) -> bool {
    let Some((token, tail)) = rest.split_once('_') else {
        return false;
    };
    !token.is_empty()
        && token.bytes().all(|b| b.is_ascii_digit())
        && is_ai_copy_suffix(tail)
}

/// Deletes AI copies saved in `archive_dir` for an ordinary dictation that had no `archive_file`
/// (Autosave off): matches ONLY `<YYYY-MM-DD>_<HH-MM-SS>_<exact_uid>_(cleaned|compare)...md`.
/// Never deletes older numeric-`<id>` copies without a UID; if any exist, adds a notice telling
/// the user they may still contain the text.
pub fn remove_unarchived_entry_ai_copies(
    archive_dir: &Path,
    entry_uid: Option<&str>,
    include_cleaned: bool,
) -> DeleteArchiveOutcome {
    let mut outcome = DeleteArchiveOutcome::default();
    if !include_cleaned || !archive_dir.exists() {
        return outcome;
    }
    let Ok(rd) = fs::read_dir(archive_dir) else {
        return outcome;
    };
    let uid_prefix = sanitize_entry_uid_key(entry_uid).map(|k| format!("{k}_"));
    let mut found_legacy_ai_copy = false;
    for entry in rd.flatten() {
        let candidate = entry.path();
        let Some(name) = candidate.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(rest) = strip_date_time_prefix(name) else {
            continue;
        };
        if let Some(ref pref) = uid_prefix
            && rest.strip_prefix(pref).is_some_and(is_ai_copy_suffix)
        {
            if let Err(e) = fs::remove_file(&candidate) {
                outcome
                    .errors
                    .push(format!("failed to remove {}: {e}", candidate.display()));
            }
        } else if is_legacy_unarchived_ai_copy(rest) {
            found_legacy_ai_copy = true;
        }
    }
    if found_legacy_ai_copy {
        outcome.notices.push(
            "Older AI copies in the archive folder without an entry ID were kept and may still contain the text."
                .to_string(),
        );
    }
    outcome
}

/// Outcome of deleting archived files for a history entry.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeleteArchiveOutcome {
    /// Hard errors (e.g. missing daily entry marker or filesystem delete failure).
    pub errors: Vec<String>,
    /// Non-fatal warnings/notices to surface to the user (e.g. legacy daily AI copies without UID).
    pub notices: Vec<String>,
}

/// Removes archived files for a deleted history entry:
/// - For a Daily layout file (`YYYY-MM-DD.md`, no `_` in stem): removes only that entry's section
///   atomically via `remove_daily_entry_section`, deletes only AI copies tagged with that entry's
///   exact UID/ID (even if the daily section itself could not be located), and never deletes older
///   UID-less AI copies from that date (recording a notice when any exist).
/// - For a per-entry or meeting file (`*_...md`): delegates to `remove_per_entry_file`.
pub fn remove_entry_archive_files(
    archive_file: &str,
    archive_dir: &Path,
    entry_uid: Option<&str>,
    entry_id: u64,
    include_cleaned: bool,
) -> DeleteArchiveOutcome {
    let mut outcome = DeleteArchiveOutcome::default();
    let p = Path::new(archive_file);
    if !p.starts_with(archive_dir) {
        if p.exists() {
            outcome.errors.push(format!(
                "refusing to modify archive file outside {}: {}",
                archive_dir.display(),
                p.display()
            ));
        }
        return outcome;
    }
    let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
        return outcome;
    };
    if !stem.contains('_') {
        if p.exists()
            && let Err(e) = remove_daily_entry_section(p, entry_uid, entry_id)
        {
            outcome.errors.push(e);
        }
        if include_cleaned
            && let Some(parent) = p.parent()
            && let Ok(rd) = fs::read_dir(parent)
        {
            let entry_key = daily_entry_file_key(entry_uid, entry_id);
            let uid_prefix = format!("{stem}_{entry_key}_");
            let legacy_prefix = format!("{stem}_");
            let mut found_legacy_ai_copy = false;
            for entry in rd.flatten() {
                let candidate = entry.path();
                let Some(name) = candidate.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if name.strip_prefix(&uid_prefix).is_some_and(is_ai_copy_suffix) {
                    if let Err(e) = fs::remove_file(&candidate) {
                        outcome
                            .errors
                            .push(format!("failed to remove {}: {e}", candidate.display()));
                    }
                } else if name
                    .strip_prefix(&legacy_prefix)
                    .is_some_and(is_ai_copy_suffix)
                {
                    found_legacy_ai_copy = true;
                }
            }
            if found_legacy_ai_copy {
                outcome.notices.push(format!(
                    "Older AI copies from {stem} without an entry ID were kept and may still contain the text."
                ));
            }
        }
        return outcome;
    }
    outcome.errors = remove_per_entry_file(archive_file, archive_dir, include_cleaned);
    outcome
}

/// Removes a per-entry or meeting archive file when a user deletes that history entry.
/// When `include_cleaned` is true, also removes sibling `<stem>_cleaned*.md` and `<stem>_compare*.md` files.
/// Returns a list of error strings for any files that could not be removed.
pub fn remove_per_entry_file(
    archive_file: &str,
    archive_dir: &Path,
    include_cleaned: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    let p = Path::new(archive_file);
    if !p.starts_with(archive_dir) {
        return errors;
    }
    let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
        return errors;
    };
    if !stem.contains('_') {
        return errors;
    }
    let _ = fs::remove_file(inprogress_marker_path(p));
    if p.exists()
        && let Err(e) = fs::remove_file(p)
    {
        errors.push(format!("failed to remove {}: {e}", p.display()));
    }
    let att_dir = crate::attachments::attachments_dir_for_meeting(p);
    if att_dir.exists()
        && att_dir.starts_with(archive_dir)
        && let Err(e) = fs::remove_dir_all(&att_dir)
    {
        errors.push(format!("failed to remove {}: {e}", att_dir.display()));
    }
    if include_cleaned
        && let Some(parent) = p.parent()
        && let Ok(rd) = fs::read_dir(parent)
    {
        let cleaned_prefix = format!("{stem}_cleaned");
        let compare_prefix = format!("{stem}_compare");
        for entry in rd.flatten() {
            let candidate = entry.path();
            let Some(name) = candidate.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.ends_with(".md")
                && (name.starts_with(&cleaned_prefix) || name.starts_with(&compare_prefix))
                && let Err(e) = fs::remove_file(&candidate)
            {
                errors.push(format!("failed to remove {}: {e}", candidate.display()));
            }
        }
    }
    errors
}

/// Loads persisted recent history from `history.jsonl` on daemon startup.
pub fn load_history(path: &Path, limit: usize) -> (VecDeque<HistoryEntry>, u64) {
    let mut entries = VecDeque::with_capacity(limit);
    let mut max_id = 0u64;
    if !path.exists() || limit == 0 {
        return (entries, 1);
    }
    let Ok(file) = fs::File::open(path) else {
        return (entries, 1);
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut entry) = serde_json::from_str::<HistoryEntry>(trimmed) {
            entry.attachments = crate::attachments::sanitize_loaded_attachments(entry.attachments);
            max_id = max_id.max(entry.id);
            if entries.len() < limit {
                entries.push_back(entry);
            }
        }
    }
    (entries, max_id + 1)
}

/// Atomically writes recent history to `history.jsonl` (unique temp + fsync + rename + dir-fsync).
pub fn save_history(path: &Path, history: &VecDeque<HistoryEntry>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create history dir {}: {e}", parent.display()))?;
    }
    let mut buf = String::new();
    for entry in history {
        let line = serde_json::to_string(entry)
            .map_err(|e| format!("failed to serialize history entry: {e}"))?;
        buf.push_str(&line);
        buf.push('\n');
    }
    atomic_write_file(path, &buf)
}

fn sanitize_slug(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if cleaned.is_empty() {
        "unk".to_string()
    } else {
        cleaned
    }
}

fn local_date_time() -> (String, String) {
    if let Ok(out) = Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let trimmed = text.trim();
        if let Some((d, t)) = trimmed.split_once(' ') {
            return (d.to_string(), t.to_string());
        }
    }
    ("1970-01-01".to_string(), "00:00:00".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(id: u64, uid: Option<String>, ts: u64, text: &str) -> HistoryEntry {
        HistoryEntry {
            id,
            entry_uid: uid,
            timestamp_ms: ts,
            lang: "fi".to_string(),
            confidence: Some(0.95),
            text: text.to_string(),
            duration_secs: 1.5,
            decode_ms: 35,
            starred: false,
            archive_file: None,
            speaker_embeddings: Default::default(),
            learnable_speakers: Vec::new(),
            attachments_dir: None,
            attachments: Vec::new(),
            last_ai_attachments_fingerprint: None,
        }
    }

    #[test]
    fn saves_daily_per_entry_live_meeting_and_persists_history() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-archive-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);

        let mut cfg = Config::default();
        cfg.archive.enabled = true;
        cfg.archive.dir = Some(tmp_root.join("archive"));
        cfg.archive.layout = "daily".to_string();

        // Simulate daemon restart where numeric `id == 1` repeats, but `entry_uid` is unique!
        let uid1 = generate_entry_uid();
        let uid2 = generate_entry_uid();
        assert_ne!(uid1, uid2);
        let entry1 = mk_entry(1, Some(uid1.clone()), 1_700_000_000_000, "**Speaker 1:** Hei maailma, testi.");
        let entry2 = mk_entry(1, Some(uid2.clone()), 1_700_000_010_000, "**Speaker 1:** Toinen kokous.");

        let daily_path = save_entry(&cfg, &entry1).unwrap().unwrap();
        let _ = save_entry(&cfg, &entry2).unwrap().unwrap();

        // Renaming Speaker 1 in entry 2 (same numeric id=1, distinct entry_uid) must NOT touch entry 1!
        rename_speaker_in_file_scoped(
            &daily_path,
            Some(&uid2),
            1,
            &entry2.text,
            "Speaker 1",
            "Liisa",
        )
        .unwrap();
        let daily_after = fs::read_to_string(&daily_path).unwrap();
        assert!(daily_after.contains("**Speaker 1:** Hei maailma, testi."));
        assert!(daily_after.contains("**Liisa:** Toinen kokous."));

        // Missing speaker label must return Err, not silent Ok.
        assert!(
            rename_speaker_in_file_scoped(
                &daily_path,
                Some(&uid2),
                1,
                &entry2.text,
                "GhostSpeaker",
                "Bob",
            )
            .is_err()
        );

        // Duplicate legacy numeric marker with identical text must error instead of mutating wrong entry.
        let dup_path = tmp_root.join("archive/dup_daily.md");
        fs::write(
            &dup_path,
            "# Dictations — 2026-12-30\n\n\
             ## 10:00:00 [FI]\n<!-- tiny-dictate-entry:1 -->\n\n**Speaker 1:** Same text.\n\n\
             ## 10:05:00 [FI]\n<!-- tiny-dictate-entry:1 -->\n\n**Speaker 1:** Same text.\n",
        )
        .unwrap();
        assert!(
            rename_speaker_in_file_scoped(
                &dup_path,
                None,
                1,
                "**Speaker 1:** Same text.",
                "Speaker 1",
                "Matti",
            )
            .is_err()
        );

        // Test discard removes non-empty cancelled meeting file AND its .inprogress marker.
        let mut cancel_live = LiveMeetingWriter::open(&cfg).unwrap().unwrap();
        let cancel_path = cancel_live.path().to_path_buf();
        let cancel_marker = inprogress_marker_path(&cancel_path);
        assert!(cancel_marker.exists());
        cancel_live.append_turn("Speaker 1", "Cancelled text.").unwrap();
        cancel_live.discard();
        assert!(!cancel_path.exists());
        assert!(!cancel_marker.exists());

        let mut live = LiveMeetingWriter::open(&cfg).unwrap().unwrap();
        let live_marker = inprogress_marker_path(live.path());
        assert!(live_marker.exists());
        live.append_turn("Speaker 1", "Aloitetaan palaveri.").unwrap();
        live.append_bookmark(42.0, "Päätös").unwrap();
        live.append_turn("Speaker 2", "Hyvä idea.").unwrap();
        let live_path = live.finish().unwrap();
        assert!(!live_marker.exists());
        rename_speaker_in_file(&live_path, "Speaker 2", "Matti").unwrap();
        let live_md = fs::read_to_string(&live_path).unwrap();
        assert!(live_md.contains("> ★ [00:42] Päätös"));
        assert!(live_md.contains("**Matti:** Hyvä idea."));

        // Save cleaned markdown without overwriting previous cleaned/compare files.
        let cleaned1 =
            save_cleaned_markdown_labeled(Some(live_path.to_str().unwrap()), &cfg.archive_dir(), 1, "compare", "# A\n\nBody").unwrap();
        let cleaned2 =
            save_cleaned_markdown_labeled(Some(live_path.to_str().unwrap()), &cfg.archive_dir(), 1, "compare", "# B\n\nBody").unwrap();
        assert_ne!(cleaned1, cleaned2);
        assert!(cleaned1.exists() && cleaned2.exists());

        let hist_path = tmp_root.join("history.jsonl");
        let mut q = VecDeque::new();
        q.push_front(entry1.clone());
        save_history(&hist_path, &q).unwrap();
        let (loaded, next_id) = load_history(&hist_path, 20);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].text, entry1.text);
        assert_eq!(next_id, 2);

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn orphan_recovery_imports_only_inprogress_meetings_and_preserves_recent_history() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-orphan-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let archive_dir = tmp_root.join("archive");
        fs::create_dir_all(&archive_dir).unwrap();

        // Create 30 already-finished (or cleared/evicted) *_meeting.md files WITHOUT .inprogress markers.
        for i in 1..=30 {
            let p = archive_dir.join(format!("2026-12-01_10-{i:02}-00_meeting.md"));
            fs::write(&p, format!("# Meeting — 2026-12-01 10:{i:02}:00\n\nOld finished #{i}.\n"))
                .unwrap();
        }

        // Create 20 recent real history entries (newest first: timestamps 2000..=2019).
        let mut history = VecDeque::new();
        for i in (0..20u64).rev() {
            history.push_back(mk_entry(
                100 + i,
                Some(generate_entry_uid()),
                2_000_000_000_000 + i * 1000,
                &format!("Recent entry #{i}"),
            ));
        }

        // Also simulate ONE genuinely crashed `_meeting_2.md` WITH an `.inprogress` marker
        // whose timestamp is newer than the oldest history entry.
        let crashed_path = archive_dir.join("2026-12-30_02-00-00_meeting_2.md");
        fs::write(
            &crashed_path,
            "# Meeting — 2026-12-30 02:00:00\n\n**Speaker 1:** Crashed mid-sentence.\n",
        )
        .unwrap();
        let crashed_marker = inprogress_marker_path(&crashed_path);
        fs::write(&crashed_marker, format!("{}\n", 2_000_000_050_000u64)).unwrap();

        let mut next_id = 200u64;
        let recovered = recover_orphan_meetings(&archive_dir, &mut history, &mut next_id, 20);
        assert_eq!(recovered, 1, "should recover ONLY the single .inprogress meeting");
        assert!(!crashed_marker.exists(), ".inprogress marker must be removed after recovery");
        assert_eq!(history.len(), 20);
        assert!(history[0].text.contains("Crashed mid-sentence."));
        // 19 of the 20 newest real entries MUST survive (not 0 of 20!).
        let recent_kept = history
            .iter()
            .filter(|h| h.text.starts_with("Recent entry #"))
            .count();
        assert_eq!(recent_kept, 19);
        assert!(
            !history.iter().any(|h| h.text.contains("Old finished")),
            "finished/cleared meetings must never be resurrected"
        );

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn live_meeting_writer_still_saves_file_when_autosave_is_off() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-meeting-autosave-off-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let mut cfg = Config::default();
        cfg.archive.enabled = false;
        cfg.archive.dir = Some(tmp_root.join("archive"));

        let mut writer = LiveMeetingWriter::open(&cfg)
            .expect("open should succeed")
            .expect("Meeting Mode must still create a file when archive.enabled is false");
        writer.append_turn("Speaker 1", "Saved even with Autosave off.").unwrap();
        let saved = writer.finalize_with_text("**Speaker 1:** Saved even with Autosave off.").unwrap().unwrap();
        assert!(saved.exists());
        let body = fs::read_to_string(&saved).unwrap();
        assert!(body.contains("Saved even with Autosave off."));

        // Also verify remove_per_entry_file removes transcript, attachments dir, and sibling AI files.
        let att_dir = crate::attachments::attachments_dir_for_meeting(&saved);
        fs::create_dir_all(&att_dir).unwrap();
        fs::write(att_dir.join("attachment-001.png"), b"png").unwrap();
        let cleaned = save_cleaned_markdown_labeled(
            Some(saved.to_str().unwrap()),
            &cfg.archive_dir(),
            1,
            "gemma",
            "Cleaned",
        )
        .unwrap();
        assert!(att_dir.exists() && cleaned.exists());
        let errs = remove_per_entry_file(saved.to_str().unwrap(), &cfg.archive_dir(), true);
        assert!(errs.is_empty(), "unexpected remove errors: {errs:?}");
        assert!(!saved.exists() && !att_dir.exists() && !cleaned.exists());

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn daily_entry_delete_removes_first_middle_last_handles_hashes_and_missing_marker() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-daily-delete-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let archive_dir = tmp_root.join("archive");
        fs::create_dir_all(&archive_dir).unwrap();

        let header = "# Dictations — 2026-12-31\n\n";
        let sec1 = "## 09:00:00 [FI] · 95%\n<!-- tiny-dictate-entry:uid-first -->\n\nFirst dictation.\n\n";
        let sec2 = "## 10:15:30 [EN] · 98%\n<!-- tiny-dictate-entry:uid-middle -->\n\nMiddle line 1.\n## Heading inside dictated text\n## 11:22:33 Looks like a time heading without marker\nMiddle line 2.\n\n";
        let sec3 = "## 12:30:45 [FI]\n<!-- tiny-dictate-entry:uid-last -->\n\nLast dictation.\n\n";
        let full = format!("{header}{sec1}{sec2}{sec3}");

        // 1. Delete FIRST entry -> 2nd and 3rd unchanged byte-for-byte.
        let p_first = archive_dir.join("2026-12-31.md");
        fs::write(&p_first, &full).unwrap();
        let out = remove_entry_archive_files(
            p_first.to_str().unwrap(),
            &archive_dir,
            Some("uid-first"),
            1,
            true,
        );
        assert!(out.errors.is_empty(), "unexpected errors removing first: {:?}", out.errors);
        assert!(out.notices.is_empty());
        assert_eq!(
            fs::read_to_string(&p_first).unwrap(),
            format!("{header}{sec2}{sec3}")
        );

        // 2. Delete MIDDLE entry (containing "##" lines and fake "## HH:MM:SS" line) -> 1st and 3rd unchanged.
        let p_mid = archive_dir.join("2026-12-30.md");
        fs::write(&p_mid, &full).unwrap();
        let out = remove_entry_archive_files(
            p_mid.to_str().unwrap(),
            &archive_dir,
            Some("uid-middle"),
            2,
            true,
        );
        assert!(out.errors.is_empty(), "unexpected errors removing middle: {:?}", out.errors);
        assert_eq!(
            fs::read_to_string(&p_mid).unwrap(),
            format!("{header}{sec1}{sec3}")
        );

        // 3. Delete LAST entry -> 1st and 2nd unchanged.
        let p_last = archive_dir.join("2026-12-29.md");
        fs::write(&p_last, &full).unwrap();
        let out = remove_entry_archive_files(
            p_last.to_str().unwrap(),
            &archive_dir,
            Some("uid-last"),
            3,
            true,
        );
        assert!(out.errors.is_empty(), "unexpected errors removing last: {:?}", out.errors);
        assert_eq!(
            fs::read_to_string(&p_last).unwrap(),
            format!("{header}{sec1}{sec2}")
        );

        // 4. Missing marker -> file unchanged byte-for-byte, clear error saying text is still in daily file.
        let p_missing = archive_dir.join("2026-12-28.md");
        fs::write(&p_missing, &full).unwrap();
        let out = remove_entry_archive_files(
            p_missing.to_str().unwrap(),
            &archive_dir,
            Some("uid-does-not-exist"),
            99,
            true,
        );
        assert_eq!(out.errors.len(), 1);
        assert!(
            out.errors[0].contains("still in the daily file"),
            "error should explain text is still in the daily file, got: {}",
            out.errors[0]
        );
        assert_eq!(
            fs::read_to_string(&p_missing).unwrap(),
            full,
            "daily file must be completely unchanged when marker is missing"
        );

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn daily_ai_copies_use_whole_uid_delete_cleanly_and_preserve_legacy_copies() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-daily-ai-copies-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let archive_dir = tmp_root.join("archive");
        fs::create_dir_all(&archive_dir).unwrap();

        let daily_path = archive_dir.join("2026-12-31.md");
        let daily_str = daily_path.to_str().unwrap();
        // Deliberately choose one UID ("uid-1") that is a prefix of another ("uid-10") and ("uid-1_extra")!
        let header = "# Dictations — 2026-12-31\n\n";
        let sec1 = "## 09:00:00 [FI]\n<!-- tiny-dictate-entry:uid-1 -->\n\nEntry one.\n\n";
        let sec2 = "## 09:05:00 [EN]\n<!-- tiny-dictate-entry:uid-10 -->\n\nEntry two.\n\n";
        let sec3 = "## 09:10:00 [FI]\n<!-- tiny-dictate-entry:uid-1_extra -->\n\nEntry three.\n\n";
        fs::write(&daily_path, format!("{header}{sec1}{sec2}{sec3}")).unwrap();

        // Save AI copies (single cleaned + labeled + compare + duplicate compare) for all three entries.
        let e1_cleaned = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            1,
            Some("uid-1"),
            "gemma",
            "E1 gemma",
        )
        .unwrap();
        let e1_plain = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            1,
            Some("uid-1"),
            "",
            "E1 plain",
        )
        .unwrap();
        let e1_compare = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            1,
            Some("uid-1"),
            "compare",
            "E1 compare",
        )
        .unwrap();
        let e1_compare2 = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            1,
            Some("uid-1"),
            "compare",
            "E1 compare 2",
        )
        .unwrap();
        let e2_cleaned = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            2,
            Some("uid-10"),
            "gemma",
            "E2 gemma",
        )
        .unwrap();
        let e2_compare = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            2,
            Some("uid-10"),
            "compare",
            "E2 compare",
        )
        .unwrap();
        let e3_cleaned = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            3,
            Some("uid-1_extra"),
            "gemma",
            "E3 gemma",
        )
        .unwrap();

        assert!(e1_cleaned.file_name().unwrap().to_str().unwrap() == "2026-12-31_uid-1_cleaned_gemma.md");
        assert!(e1_compare.file_name().unwrap().to_str().unwrap() == "2026-12-31_uid-1_compare.md");
        assert!(e2_cleaned.file_name().unwrap().to_str().unwrap() == "2026-12-31_uid-10_cleaned_gemma.md");

        // Fallback to numeric ID when entry_uid is None.
        let no_uid_cleaned = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            77,
            None,
            "qwen",
            "No uid",
        )
        .unwrap();
        assert_eq!(
            no_uid_cleaned.file_name().unwrap().to_str().unwrap(),
            "2026-12-31_77_cleaned_qwen.md"
        );

        // Meeting files must keep their original <stem>_<suffix>.md naming unchanged.
        let meeting_path = archive_dir.join("2026-12-31_10-00-00_meeting.md");
        fs::write(&meeting_path, "# Meeting\n\nHi.\n").unwrap();
        let meeting_ai = save_cleaned_markdown_for_entry(
            Some(meeting_path.to_str().unwrap()),
            &archive_dir,
            5,
            Some("uid-meeting"),
            "gemma",
            "Meeting cleaned",
        )
        .unwrap();
        assert_eq!(
            meeting_ai.file_name().unwrap().to_str().unwrap(),
            "2026-12-31_10-00-00_meeting_cleaned_gemma.md"
        );

        // Create an older pre-UID AI copy for the same date.
        let legacy_copy = archive_dir.join("2026-12-31_cleaned_gemma.md");
        fs::write(&legacy_copy, "Legacy AI copy without UID.\n").unwrap();

        // Delete Entry 1 ("uid-1"): removes ONLY Entry 1's section + Entry 1's AI copies,
        // preserves uid-10, uid-1_extra, numeric-id 77, meeting AI copy, AND legacy copy,
        // and reports a notice about older AI copies from that day!
        let out1 = remove_entry_archive_files(daily_str, &archive_dir, Some("uid-1"), 1, true);
        assert!(out1.errors.is_empty(), "unexpected errors: {:?}", out1.errors);
        assert_eq!(out1.notices.len(), 1);
        assert!(
            out1.notices[0].starts_with("Older AI copies")
                && out1.notices[0].contains("may still contain the text"),
            "unexpected notice: {:?}",
            out1.notices
        );
        assert!(!e1_cleaned.exists() && !e1_plain.exists() && !e1_compare.exists() && !e1_compare2.exists());
        assert!(e2_cleaned.exists() && e2_compare.exists(), "uid-10 AI copies must NOT be touched");
        assert!(e3_cleaned.exists(), "uid-1_extra AI copy must NOT be touched");
        assert!(no_uid_cleaned.exists(), "entry 77 AI copy must NOT be touched");
        assert!(meeting_ai.exists(), "meeting AI copy must NOT be touched");
        assert!(legacy_copy.exists(), "legacy AI copy without UID must NEVER be deleted");
        assert_eq!(fs::read_to_string(&daily_path).unwrap(), format!("{header}{sec2}{sec3}"));

        // If an entry's section is missing from the daily file, STILL delete its AI copies and keep the error!
        let ghost_ai = save_cleaned_markdown_for_entry(
            Some(daily_str),
            &archive_dir,
            88,
            Some("uid-missing-section"),
            "compare",
            "Ghost compare",
        )
        .unwrap();
        assert!(ghost_ai.exists());
        let out_missing = remove_entry_archive_files(
            daily_str,
            &archive_dir,
            Some("uid-missing-section"),
            88,
            true,
        );
        assert!(!ghost_ai.exists(), "AI copies must still be deleted even when daily section is missing");
        assert_eq!(out_missing.errors.len(), 1);
        assert!(out_missing.errors[0].contains("still in the daily file"));
        assert_eq!(out_missing.notices.len(), 1);

        // Remove the legacy copy manually and delete Entry 2 ("uid-10"): notice should disappear!
        fs::remove_file(&legacy_copy).unwrap();
        let out2 = remove_entry_archive_files(daily_str, &archive_dir, Some("uid-10"), 2, true);
        assert!(out2.errors.is_empty());
        assert!(out2.notices.is_empty(), "no notice expected when no legacy AI copies exist");
        assert!(!e2_cleaned.exists() && !e2_compare.exists());
        assert!(e3_cleaned.exists());

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn unarchived_ai_copies_use_whole_uid_delete_cleanly_and_preserve_legacy_copies() {
        let tmp_root = std::env::temp_dir().join(format!(
            "tiny-dictate-unarchived-ai-copies-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let archive_dir = tmp_root.join("archive");
        fs::create_dir_all(&archive_dir).unwrap();

        // Save AI copies with Autosave off (raw_archive_file = None) for overlapping UIDs.
        let e1_plain = save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            1,
            Some("uid-1"),
            "",
            "E1 plain",
        )
        .unwrap();
        let e1_gemma = save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            1,
            Some("uid-1"),
            "gemma",
            "E1 gemma",
        )
        .unwrap();
        let e1_cmp = save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            1,
            Some("uid-1"),
            "compare",
            "E1 compare",
        )
        .unwrap();
        let e1_cmp2 = save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            1,
            Some("uid-1"),
            "compare",
            "E1 compare 2",
        )
        .unwrap();
        let e2_gemma = save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            2,
            Some("uid-10"),
            "gemma",
            "E2 gemma",
        )
        .unwrap();
        let e3_gemma = save_cleaned_markdown_for_entry(
            None,
            &archive_dir,
            3,
            Some("uid-1_extra"),
            "gemma",
            "E3 gemma",
        )
        .unwrap();

        assert!(e1_plain.file_name().unwrap().to_str().unwrap().ends_with("_uid-1_cleaned.md"));
        assert!(e1_gemma.file_name().unwrap().to_str().unwrap().ends_with("_uid-1_cleaned_gemma.md"));
        assert!(e1_cmp.file_name().unwrap().to_str().unwrap().ends_with("_uid-1_compare.md"));
        assert!(e2_gemma.file_name().unwrap().to_str().unwrap().ends_with("_uid-10_cleaned_gemma.md"));

        // Older pre-UID unarchived AI copies (<date>_<time>_<id>_cleaned/compare.md) plus
        // unrelated per-entry & meeting AI copies that must never be confused with legacy copies.
        let legacy_clean = archive_dir.join("2026-12-31_10-00-00_1_cleaned.md");
        let legacy_cmp = archive_dir.join("2026-12-31_10-00-00_1_compare.md");
        let per_entry_ai = archive_dir.join("2026-12-31_10-00-00_fi_cleaned_gemma.md");
        let meeting_ai = archive_dir.join("2026-12-31_10-00-00_meeting_cleaned_gemma.md");
        fs::write(&legacy_clean, "Legacy cleaned.\n").unwrap();
        fs::write(&legacy_cmp, "Legacy compare.\n").unwrap();
        fs::write(&per_entry_ai, "Per-entry cleaned.\n").unwrap();
        fs::write(&meeting_ai, "Meeting cleaned.\n").unwrap();

        // Deleting uid-1 removes ONLY uid-1's copies, preserves uid-10, uid-1_extra, legacy, per-entry & meeting,
        // and returns a capitalized notice about older AI copies.
        let out1 = remove_unarchived_entry_ai_copies(&archive_dir, Some("uid-1"), true);
        assert!(out1.errors.is_empty(), "unexpected errors: {:?}", out1.errors);
        assert_eq!(out1.notices.len(), 1);
        assert!(
            out1.notices[0].starts_with("Older AI copies")
                && out1.notices[0].contains("may still contain the text"),
            "unexpected notice: {:?}",
            out1.notices
        );
        assert!(!e1_plain.exists() && !e1_gemma.exists() && !e1_cmp.exists() && !e1_cmp2.exists());
        assert!(e2_gemma.exists(), "uid-10 copy must not be touched");
        assert!(e3_gemma.exists(), "uid-1_extra copy must not be touched");
        assert!(legacy_clean.exists() && legacy_cmp.exists(), "older copies without UID must NEVER be deleted");
        assert!(per_entry_ai.exists() && meeting_ai.exists());

        // Deleting an older history entry with entry_uid = None must NOT delete numeric-ID legacy copies,
        // and must still report the notice.
        let out_none = remove_unarchived_entry_ai_copies(&archive_dir, None, true);
        assert!(out_none.errors.is_empty());
        assert_eq!(out_none.notices.len(), 1);
        assert!(legacy_clean.exists() && legacy_cmp.exists());

        // Once legacy copies are gone, deleting uid-10 leaves no notice (per-entry & meeting AI files do not trigger it).
        fs::remove_file(&legacy_clean).unwrap();
        fs::remove_file(&legacy_cmp).unwrap();
        let out2 = remove_unarchived_entry_ai_copies(&archive_dir, Some("uid-10"), true);
        assert!(out2.errors.is_empty());
        assert!(out2.notices.is_empty(), "per-entry/meeting AI copies must not trigger legacy notice: {:?}", out2.notices);
        assert!(!e2_gemma.exists());
        assert!(e3_gemma.exists() && per_entry_ai.exists() && meeting_ai.exists());

        let _ = fs::remove_dir_all(&tmp_root);
    }
}
