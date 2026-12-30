//! Platform-neutral Meeting Attachments model, image validation/sanitization,
//! private archive storage (`<stem>_attachments/`), analysis caching, and Markdown
//! timeline helpers shared between Linux desktop and Android.

use crate::archive::{atomic_write_file, fsync_dir};
use crate::models::sha256_hex;
use crate::speaker::format_mmss;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Hard security/resource bounds for attached images.
pub const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024; // 25 MiB
pub const MIN_IMAGE_DIM: u32 = 16;
pub const MAX_IMAGE_DIM: u32 = 12_000;

pub const METADATA_SCHEMA_VERSION: u32 = 1;
pub const ANALYSIS_CACHE_SCHEMA_VERSION: u32 = 1;
pub const METADATA_FILE_NAME: &str = "metadata.json";
pub const ANALYSIS_CACHE_FILE_NAME: &str = "analysis.json";

static ATT_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentStatus {
    #[default]
    Pending,
    Analyzing,
    Analyzed,
    Failed,
}

/// Validated structured output from local vision AI (`Qwen3-VL-8B-Vision`),
/// keeping OCR text, visual observations, and uncertainty explicitly separated
/// and editable by the user before summary generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualAnalysis {
    #[serde(default = "default_content_type")]
    pub content_type: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub extracted_text: String,
    #[serde(default)]
    pub visual_observations: Vec<String>,
    #[serde(default)]
    pub uncertainty: Vec<String>,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub prompt_version: String,
    #[serde(default)]
    pub image_sha256: String,
    #[serde(default)]
    pub analyzed_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f32>,
    #[serde(default)]
    pub user_edited: bool,
}

fn default_content_type() -> String {
    "other".to_string()
}

/// A single meeting attachment (screenshot, slide, document photograph, whiteboard, etc.).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeetingAttachment {
    pub id: String,
    pub timestamp_secs: f32,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_filename: Option<String>,
    /// Relative path from the archive directory (next to `<stem>.md`), e.g.
    /// `2026-12-30_10-30-00_meeting_attachments/attachment-001.png`.
    pub relative_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_filename: Option<String>,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "default_true")]
    pub include_in_ai: bool,
    #[serde(default)]
    pub status: AttachmentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<VisualAnalysis>,
    #[serde(default)]
    pub created_at_ms: u64,
}

fn default_true() -> bool {
    true
}

/// Partial update sent by GUI/CLI when editing an attachment's metadata or reviewed analysis.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttachmentPatch {
    pub title: Option<String>,
    pub comment: Option<String>,
    pub timestamp_secs: Option<f32>,
    pub include_in_ai: Option<bool>,
    pub analysis_summary: Option<String>,
    pub analysis_extracted_text: Option<String>,
    pub analysis_observations: Option<Vec<String>>,
    pub analysis_uncertainty: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentMetadataFile {
    pub schema_version: u32,
    pub attachments: Vec<MeetingAttachment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttachmentAnalysisCacheFile {
    pub schema_version: u32,
    pub entries: BTreeMap<String, VisualAnalysis>,
}

/// Detected image format & pixel dimensions validated strictly from file magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedImageInfo {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
}

/// Validates image format (PNG, JPEG, WebP), size, and dimensions strictly from raw bytes.
pub fn validate_image_bytes(bytes: &[u8]) -> Result<ValidatedImageInfo, String> {
    if bytes.is_empty() {
        return Err("image file is empty".to_string());
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "image exceeds maximum allowed size of {} MiB ({:.1} MiB provided)",
            MAX_ATTACHMENT_BYTES / (1024 * 1024),
            bytes.len() as f64 / (1024.0 * 1024.0)
        ));
    }

    let (format, width, height) = if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (w, h) = parse_png_dims(bytes)?;
        (ImageFormat::Png, w, h)
    } else if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let (w, h) = parse_jpeg_dims(bytes)?;
        (ImageFormat::Jpeg, w, h)
    } else if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (w, h) = parse_webp_dims(bytes)?;
        (ImageFormat::Webp, w, h)
    } else {
        return Err("unsupported image format (expected PNG, JPEG, or WebP)".to_string());
    };

    if width < MIN_IMAGE_DIM || height < MIN_IMAGE_DIM {
        return Err(format!(
            "image dimensions {width}x{height} are too small (minimum {MIN_IMAGE_DIM}x{MIN_IMAGE_DIM})"
        ));
    }
    if width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return Err(format!(
            "image dimensions {width}x{height} exceed maximum {MAX_IMAGE_DIM}x{MAX_IMAGE_DIM}"
        ));
    }

    Ok(ValidatedImageInfo {
        format,
        width,
        height,
    })
}

fn parse_png_dims(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return Err("invalid PNG header (missing IHDR)".to_string());
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Ok((w, h))
}

fn parse_jpeg_dims(bytes: &[u8]) -> Result<(u32, u32), String> {
    let mut i = 2usize;
    while i + 3 < bytes.len() {
        while i < bytes.len() && bytes[i] != 0xFF {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Standalone markers without length
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            return Err("truncated JPEG segment".to_string());
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && seg_len >= 7 {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Ok((w, h));
        }
        if marker == 0xDA {
            // SOS reached before SOF
            break;
        }
        i += seg_len;
    }
    Err("invalid JPEG header (missing SOF frame)".to_string())
}

fn validate_webp_chunks(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err("invalid WebP RIFF header".to_string());
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size < 4 || riff_size.saturating_add(8) > bytes.len() {
        return Err(format!(
            "truncated WebP container (RIFF header declares {} bytes, file has {})",
            riff_size.saturating_add(8),
            bytes.len()
        ));
    }
    let mut i = 12usize;
    let end = riff_size.saturating_add(8);
    if i >= end {
        return Err("empty WebP container (no chunks)".to_string());
    }
    while i < end {
        if i + 8 > end {
            return Err("truncated WebP chunk header".to_string());
        }
        let fourcc = String::from_utf8_lossy(&bytes[i..i + 4]);
        let chunk_len =
            u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        let padded = chunk_len.saturating_add(chunk_len & 1);
        let next = i.saturating_add(8).saturating_add(padded);
        if next > end || next > bytes.len() {
            return Err(format!(
                "truncated WebP chunk '{fourcc}' (declared {chunk_len} bytes)"
            ));
        }
        i = next;
    }
    Ok(())
}

fn parse_webp_dims(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() < 30 {
        return Err("truncated WebP file".to_string());
    }
    validate_webp_chunks(bytes)?;
    let chunk = &bytes[12..16];
    if chunk == b"VP8X" && bytes.len() >= 30 {
        let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
        let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
        return Ok((w, h));
    }
    if chunk == b"VP8L" && bytes.len() >= 25 && bytes[20] == 0x2F {
        let b0 = bytes[21] as u32;
        let b1 = bytes[22] as u32;
        let b2 = bytes[23] as u32;
        let b3 = bytes[24] as u32;
        let w = 1 + (b0 | ((b1 & 0x3F) << 8));
        let h = 1 + (((b1 & 0xC0) >> 6) | (b2 << 2) | ((b3 & 0x0F) << 10));
        return Ok((w, h));
    }
    if chunk == b"VP8 " && bytes.len() >= 30 && bytes[23] == 0x9D && bytes[24] == 0x01 && bytes[25] == 0x2A {
        let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
        let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
        return Ok((w, h));
    }
    Err("invalid or unsupported WebP header".to_string())
}

/// Pure-Rust metadata scrubber removing GPS/EXIF/XMP/camera comments from JPEG, PNG, and WebP.
/// - For JPEG: strips all metadata segments (APP1/APP2/APP12/APP13/COM) while preserving a
///   minimal 34-byte synthetic EXIF Orientation-only APP1 block when Orientation is 2..=8 so
///   sideways phone photos stay properly oriented without keeping any GPS/camera metadata.
/// - For PNG: removes `eXIf`, `tEXt`, `iTXt`, `zTXt`, and `tIME` chunks.
/// - For WebP: removes `EXIF` and `XMP ` chunks, clears their `VP8X` flags, and updates RIFF size.
pub fn strip_metadata_pure_rust(bytes: &[u8], format: ImageFormat) -> Result<Vec<u8>, String> {
    match format {
        ImageFormat::Jpeg => Ok(strip_jpeg_metadata(bytes)),
        ImageFormat::Png => Ok(strip_png_metadata(bytes)),
        ImageFormat::Webp => strip_webp_metadata(bytes),
    }
}

/// Parses EXIF Orientation tag (`0x0112`, valid range `1..=8`) from a JPEG APP1 `Exif\0\0` payload.
pub fn parse_jpeg_exif_orientation(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 3 < bytes.len() {
        while i < bytes.len() && bytes[i] != 0xFF {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if marker == 0xE1 && seg_len >= 16 {
            let payload = &bytes[i + 2..i + seg_len];
            if let Some(tiff) = payload.strip_prefix(b"Exif\0\0")
                && let Some(orient) = parse_tiff_orientation(tiff)
            {
                return Some(orient);
            }
        }
        i += seg_len;
    }
    None
}

fn parse_tiff_orientation(tiff: &[u8]) -> Option<u16> {
    if tiff.len() < 8 {
        return None;
    }
    let le = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let rd16 = |off: usize| -> Option<u16> {
        let s = tiff.get(off..off + 2)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let rd32 = |off: usize| -> Option<u32> {
        let s = tiff.get(off..off + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    if rd16(2)? != 42 {
        return None;
    }
    let ifd0 = rd32(4)? as usize;
    let count = rd16(ifd0)? as usize;
    for idx in 0..count.min(128) {
        let entry = ifd0.checked_add(2)?.checked_add(idx.checked_mul(12)?)?;
        if entry + 12 > tiff.len() {
            break;
        }
        if rd16(entry)? == 0x0112 {
            // Tag 0x0112 = Orientation (SHORT, count=1)
            let ty = rd16(entry + 2)?;
            let cnt = rd32(entry + 4)?;
            if ty == 3 && cnt >= 1 {
                let val = rd16(entry + 8)?;
                if (1..=8).contains(&val) {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn minimal_exif_orientation_app1(orientation: u16) -> [u8; 36] {
    let mut seg = [0u8; 36];
    seg[0] = 0xFF;
    seg[1] = 0xE1;
    // Segment length excludes the 2 marker bytes: 34 bytes.
    seg[2..4].copy_from_slice(&34u16.to_be_bytes());
    seg[4..10].copy_from_slice(b"Exif\0\0");
    // Little-endian TIFF header
    seg[10..12].copy_from_slice(b"II");
    seg[12..14].copy_from_slice(&42u16.to_le_bytes());
    seg[14..18].copy_from_slice(&8u32.to_le_bytes());
    // IFD0: 1 entry (Orientation 0x0112, SHORT=3, count=1, value=orientation)
    seg[18..20].copy_from_slice(&1u16.to_le_bytes());
    seg[20..22].copy_from_slice(&0x0112u16.to_le_bytes());
    seg[22..24].copy_from_slice(&3u16.to_le_bytes());
    seg[24..28].copy_from_slice(&1u32.to_le_bytes());
    seg[28..30].copy_from_slice(&orientation.to_le_bytes());
    // seg[30..32] padding = 0; seg[32..36] next IFD = 0
    seg
}

fn strip_jpeg_metadata(bytes: &[u8]) -> Vec<u8> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return bytes.to_vec();
    }
    let orientation = parse_jpeg_exif_orientation(bytes).filter(|&o| (2..=8).contains(&o));
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[0..2]);
    if let Some(orient) = orientation {
        out.extend_from_slice(&minimal_exif_orientation_app1(orient));
    }
    let mut i = 2usize;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            out.extend_from_slice(&bytes[i..]);
            break;
        }
        let marker_start = i;
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            out.extend_from_slice(&bytes[marker_start..]);
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            // SOS or EOI: copy rest verbatim.
            out.extend_from_slice(&bytes[marker_start..]);
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            out.extend_from_slice(&bytes[marker_start..i]);
            continue;
        }
        if i + 2 > bytes.len() {
            out.extend_from_slice(&bytes[marker_start..]);
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            out.extend_from_slice(&bytes[marker_start..]);
            break;
        }
        // Strip APP1 (EXIF/GPS/XMP), APP2 (ICC/Flashpix), APP12/13/14 (Photoshop/IPTC), COM.
        let strip = matches!(marker, 0xE1 | 0xE2 | 0xEC | 0xED | 0xEE | 0xFE);
        if !strip {
            out.extend_from_slice(&bytes[marker_start..i + seg_len]);
        }
        i += seg_len;
    }
    out
}

fn strip_webp_metadata(bytes: &[u8]) -> Result<Vec<u8>, String> {
    validate_webp_chunks(bytes)?;
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let end = riff_size.saturating_add(8);
    let mut out = Vec::with_capacity(end);
    out.extend_from_slice(&bytes[0..12]);
    let mut i = 12usize;
    while i < end {
        let fourcc = &bytes[i..i + 4];
        let chunk_len =
            u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        let padded = chunk_len.saturating_add(chunk_len & 1);
        let total = 8usize.saturating_add(padded);
        if i + total > end || i + total > bytes.len() {
            return Err(format!(
                "truncated WebP chunk '{}'",
                String::from_utf8_lossy(fourcc)
            ));
        }
        if fourcc == b"EXIF" || fourcc == b"XMP " {
            i += total;
            continue;
        }
        let chunk_start = out.len();
        out.extend_from_slice(&bytes[i..i + total]);
        if fourcc == b"VP8X" && chunk_len >= 10 {
            // Clear VP8X EXIF (bit 3 = 0x08) and XMP (bit 2 = 0x04) metadata flags.
            out[chunk_start + 8] &= !(0x08 | 0x04);
        }
        i += total;
    }
    let new_riff_size = (out.len().saturating_sub(8)) as u32;
    out[4..8].copy_from_slice(&new_riff_size.to_le_bytes());
    Ok(out)
}

fn strip_png_metadata(bytes: &[u8]) -> Vec<u8> {
    if bytes.len() < 8 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[0..8]);
    let mut i = 8usize;
    while i + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        let chunk_type = &bytes[i + 4..i + 8];
        let total = 12usize.saturating_add(len);
        if i + total > bytes.len() {
            out.extend_from_slice(&bytes[i..]);
            break;
        }
        let strip = matches!(chunk_type, b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt" | b"tIME");
        if !strip {
            out.extend_from_slice(&bytes[i..i + total]);
        }
        i += total;
    }
    out
}

/// Computes the sibling attachment directory path for a meeting Markdown file:
/// `2026-12-30_10-30-00_meeting.md` -> `2026-12-30_10-30-00_meeting_attachments`.
pub fn attachments_dir_for_meeting(meeting_md: &Path) -> PathBuf {
    let parent = meeting_md.parent().unwrap_or_else(|| Path::new("."));
    let stem = meeting_md
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("meeting");
    parent.join(format!("{stem}_attachments"))
}

/// Formats a meeting attachment reference block for Markdown timelines:
///
/// ```markdown
/// > 📎 [12:35] December sales presentation
///
/// ![December sales presentation](2026-12-30_10-30-00_meeting_attachments/attachment-001.png)
/// ```
pub fn format_attachment_markdown(att: &MeetingAttachment) -> String {
    let ts = format_mmss(att.timestamp_secs);
    let title = sanitize_markdown_label(if att.title.trim().is_empty() {
        att.original_filename
            .as_deref()
            .unwrap_or(att.filename.as_str())
    } else {
        att.title.as_str()
    });
    let comment_suffix = if att.comment.trim().is_empty() {
        String::new()
    } else {
        format!(" — {}", sanitize_markdown_label(&att.comment))
    };
    format!(
        "> 📎 [{ts}] {title}{comment_suffix}\n\n![{title}]({})",
        att.relative_path
    )
}

fn sanitize_markdown_label(raw: &str) -> String {
    raw.trim()
        .replace(['\r', '\n'], " ")
        .replace(['[', ']'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Generates a stable unique attachment ID (e.g. `att-001-a3f9c2`).
pub fn generate_attachment_id(seq_num: usize) -> String {
    let ms = now_ms();
    let seq = ATT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rnd = [0u8; 3];
    if let Ok(mut f) = File::open("/dev/urandom") {
        use std::io::Read as _;
        let _ = f.read_exact(&mut rnd);
    } else {
        let mix = ms ^ (seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        rnd.copy_from_slice(&mix.to_le_bytes()[..3]);
    }
    format!(
        "att-{seq_num:03}-{:02x}{:02x}{:02x}",
        rnd[0], rnd[1], rnd[2]
    )
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Ensures a directory exists with restricted `0700` permissions on Unix.
pub fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("failed creating attachments dir {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Writes raw bytes atomically to `dest` with `0600` permissions on Unix + fsync + parent dir fsync.
pub fn atomic_write_bytes_private(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment.bin");
    let pid = std::process::id();
    let seq = ATT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp.{pid}.{seq}"));
    let res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp)
            .map_err(|e| format!("failed creating temp attachment {}: {e}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        f.write_all(bytes)
            .map_err(|e| format!("failed writing attachment {}: {e}", tmp.display()))?;
        f.flush()
            .map_err(|e| format!("failed flushing attachment {}: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("failed fsyncing attachment {}: {e}", tmp.display()))?;
        drop(f);
        fs::rename(&tmp, dest)
            .map_err(|e| format!("failed finalizing attachment {}: {e}", dest.display()))?;
        fsync_dir(parent);
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Stores validated & sanitized image bytes into `attachments_dir`, allocating a unique
/// sequential filename (`attachment-001.png`, `attachment-002.jpg`, ...), optionally storing
/// a pre-rendered JPEG/PNG thumbnail, and returning a new [`MeetingAttachment`].
/// Never modifies or deletes any caller source file.
#[allow(clippy::too_many_arguments)]
pub fn store_attachment_bytes(
    attachments_dir: &Path,
    raw_or_sanitized_bytes: &[u8],
    already_sanitized: bool,
    thumbnail_bytes: Option<&[u8]>,
    timestamp_secs: f32,
    original_filename: Option<&str>,
    title: Option<&str>,
    comment: Option<&str>,
) -> Result<MeetingAttachment, String> {
    let info = validate_image_bytes(raw_or_sanitized_bytes)?;
    let final_bytes = if already_sanitized {
        raw_or_sanitized_bytes.to_vec()
    } else {
        strip_metadata_pure_rust(raw_or_sanitized_bytes, info.format)?
    };
    let final_info = validate_image_bytes(&final_bytes)?;

    ensure_private_dir(attachments_dir)?;

    let ext = final_info.format.extension();
    let mut seq = 1usize;
    let filename = loop {
        let candidate = format!("attachment-{seq:03}.{ext}");
        let exists_any_ext = ["png", "jpg", "webp"]
            .iter()
            .any(|e| attachments_dir.join(format!("attachment-{seq:03}.{e}")).exists());
        if !exists_any_ext {
            break candidate;
        }
        seq += 1;
    };

    let dest = attachments_dir.join(&filename);
    atomic_write_bytes_private(&dest, &final_bytes)?;

    let thumbnail_filename = if let Some(tb) = thumbnail_bytes
        && !tb.is_empty()
    {
        let thumb_ext = if tb.starts_with(b"\x89PNG") {
            "png"
        } else {
            "jpg"
        };
        let tname = format!("thumb-{seq:03}.{thumb_ext}");
        let tpath = attachments_dir.join(&tname);
        if atomic_write_bytes_private(&tpath, tb).is_ok() {
            Some(tname)
        } else {
            None
        }
    } else {
        None
    };

    let dir_name = attachments_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachments");
    let relative_path = format!("{dir_name}/{filename}");
    let sha256 = sha256_hex(&final_bytes);

    let default_title = original_filename
        .and_then(|n| Path::new(n).file_stem().and_then(|s| s.to_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Attachment {seq}"));
    let clean_title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(default_title);

    Ok(MeetingAttachment {
        id: generate_attachment_id(seq),
        timestamp_secs: timestamp_secs.max(0.0),
        filename,
        thumbnail_filename,
        relative_path,
        original_filename: original_filename.map(str::to_string),
        mime_type: final_info.format.mime_type().to_string(),
        width: final_info.width,
        height: final_info.height,
        size_bytes: final_bytes.len() as u64,
        sha256,
        title: clean_title,
        comment: comment.unwrap_or("").trim().to_string(),
        include_in_ai: true,
        status: AttachmentStatus::Pending,
        error: None,
        analysis: None,
        created_at_ms: now_ms(),
    })
}

/// Shared strict check that an attachment or thumbnail filename is a single normal path
/// component with an allowed image extension (`.png`, `.jpg`, `.jpeg`, `.webp`), with zero
/// path separators, drive/colon prefixes, NUL bytes, or `..` traversal segments.
pub fn is_safe_image_filename(name: &str) -> bool {
    if name.is_empty() || name.trim() != name || name.contains('\0') {
        return false;
    }
    if name.contains('/') || name.contains('\\') || name.contains(':') || name.contains("..") {
        return false;
    }
    let mut comps = Path::new(name).components();
    let Some(std::path::Component::Normal(_)) = comps.next() else {
        return false;
    };
    if comps.next().is_some() {
        return false;
    }
    matches!(
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp")
    )
}

/// Safely resolves a single-component image filename inside `attachments_dir`, rejecting
/// unsafe names and symlink targets.
pub fn safe_attachment_path(attachments_dir: &Path, filename: &str) -> Result<PathBuf, String> {
    if !is_safe_image_filename(filename) {
        return Err(format!("unsafe attachment filename: '{filename}'"));
    }
    let path = attachments_dir.join(filename);
    if let Ok(meta) = fs::symlink_metadata(&path)
        && meta.file_type().is_symlink()
    {
        return Err(format!("refusing symlink attachment file: '{filename}'"));
    }
    Ok(path)
}

/// Filters loaded attachment metadata so invalid/traversal `filename` entries are dropped and
/// invalid/traversal `thumbnail_filename` values are cleared.
pub fn sanitize_loaded_attachments(atts: Vec<MeetingAttachment>) -> Vec<MeetingAttachment> {
    atts.into_iter()
        .filter(|att| is_safe_image_filename(&att.filename))
        .map(|mut att| {
            if let Some(ref thumb) = att.thumbnail_filename
                && !is_safe_image_filename(thumb)
            {
                att.thumbnail_filename = None;
            }
            att
        })
        .collect()
}

pub fn load_metadata(attachments_dir: &Path) -> Result<Vec<MeetingAttachment>, String> {
    let path = attachments_dir.join(METADATA_FILE_NAME);
    if !path.exists() {
        return Ok(Vec::new());
    }
    if let Ok(meta) = fs::symlink_metadata(&path)
        && meta.file_type().is_symlink()
    {
        return Err(format!("refusing symlink metadata file: {}", path.display()));
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
    let parsed: AttachmentMetadataFile = serde_json::from_str(&raw)
        .map_err(|e| format!("failed parsing {}: {e}", path.display()))?;
    Ok(sanitize_loaded_attachments(parsed.attachments))
}

pub fn save_metadata(attachments_dir: &Path, attachments: &[MeetingAttachment]) -> Result<(), String> {
    ensure_private_dir(attachments_dir)?;
    let path = attachments_dir.join(METADATA_FILE_NAME);
    let payload = AttachmentMetadataFile {
        schema_version: METADATA_SCHEMA_VERSION,
        attachments: attachments.to_vec(),
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("failed serializing attachment metadata: {e}"))?;
    atomic_write_file(&path, &json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn cache_key(sha256: &str, model_id: &str, prompt_version: &str) -> String {
    format!("{sha256}:{model_id}:{prompt_version}")
}

pub fn load_analysis_cache(attachments_dir: &Path) -> AttachmentAnalysisCacheFile {
    let path = attachments_dir.join(ANALYSIS_CACHE_FILE_NAME);
    let Ok(raw) = fs::read_to_string(&path) else {
        return AttachmentAnalysisCacheFile {
            schema_version: ANALYSIS_CACHE_SCHEMA_VERSION,
            entries: BTreeMap::new(),
        };
    };
    serde_json::from_str(&raw).unwrap_or_else(|_| AttachmentAnalysisCacheFile {
        schema_version: ANALYSIS_CACHE_SCHEMA_VERSION,
        entries: BTreeMap::new(),
    })
}

pub fn save_analysis_cache(
    attachments_dir: &Path,
    cache: &AttachmentAnalysisCacheFile,
) -> Result<(), String> {
    ensure_private_dir(attachments_dir)?;
    let path = attachments_dir.join(ANALYSIS_CACHE_FILE_NAME);
    let json = serde_json::to_string_pretty(cache)
        .map_err(|e| format!("failed serializing analysis cache: {e}"))?;
    atomic_write_file(&path, &json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Removes ONLY the archived image and thumbnail inside `attachments_dir` (never touches any
/// original source image, traversal path, or symlink outside the archive).
pub fn remove_attachment_files(attachments_dir: &Path, att: &MeetingAttachment) {
    if let Ok(img) = safe_attachment_path(attachments_dir, &att.filename) {
        let _ = fs::remove_file(&img);
    }
    if let Some(ref thumb) = att.thumbnail_filename
        && let Ok(tp) = safe_attachment_path(attachments_dir, thumb)
    {
        let _ = fs::remove_file(&tp);
    }
}

/// Applies a user edit patch to a [`MeetingAttachment`] in place.
pub fn apply_patch(att: &mut MeetingAttachment, patch: &AttachmentPatch) {
    if let Some(ref title) = patch.title {
        let t = title.trim();
        if !t.is_empty() {
            att.title = t.to_string();
        }
    }
    if let Some(ref comment) = patch.comment {
        att.comment = comment.trim().to_string();
    }
    if let Some(ts) = patch.timestamp_secs
        && ts.is_finite()
        && ts >= 0.0
    {
        att.timestamp_secs = ts;
    }
    if let Some(inc) = patch.include_in_ai {
        att.include_in_ai = inc;
    }
    let edited_analysis = patch.analysis_summary.is_some()
        || patch.analysis_extracted_text.is_some()
        || patch.analysis_observations.is_some()
        || patch.analysis_uncertainty.is_some();
    if edited_analysis {
        let analysis = att.analysis.get_or_insert_with(|| VisualAnalysis {
            content_type: "other".to_string(),
            summary: String::new(),
            extracted_text: String::new(),
            visual_observations: Vec::new(),
            uncertainty: Vec::new(),
            model_id: "manual".to_string(),
            prompt_version: "manual".to_string(),
            image_sha256: att.sha256.clone(),
            analyzed_at_ms: now_ms(),
            duration_secs: None,
            user_edited: true,
        });
        if let Some(ref s) = patch.analysis_summary {
            analysis.summary = s.trim().to_string();
        }
        if let Some(ref t) = patch.analysis_extracted_text {
            analysis.extracted_text = t.trim().to_string();
        }
        if let Some(ref obs) = patch.analysis_observations {
            analysis.visual_observations = obs
                .iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
        }
        if let Some(ref unc) = patch.analysis_uncertainty {
            analysis.uncertainty = unc
                .iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
        }
        analysis.user_edited = true;
        att.status = AttachmentStatus::Analyzed;
        att.error = None;
    }
}

/// Deterministic fingerprint of included attachments and their reviewed visual analyses.
/// Used to detect when an existing AI summary has become outdated because attachments were
/// added, edited, toggled, retimed, or removed.
pub fn attachments_fingerprint(attachments: &[MeetingAttachment]) -> String {
    let mut buf = String::new();
    for att in attachments {
        if !att.include_in_ai {
            continue;
        }
        use std::fmt::Write as _;
        let _ = writeln!(
            buf,
            "{}|{:.1}|{}|{}|{}",
            att.id, att.timestamp_secs, att.sha256, att.title, att.comment
        );
        if let Some(ref a) = att.analysis {
            let _ = writeln!(
                buf,
                "A|{}|{}|{}|{}|{}",
                a.content_type,
                a.summary,
                a.extracted_text,
                a.visual_observations.join("\x1f"),
                a.uncertainty.join("\x1f")
            );
        }
    }
    if buf.is_empty() {
        return String::new();
    }
    sha256_hex(buf.as_bytes())
}

/// Appends or updates an attachment's `> 📎` + `![...](relative_path)` block in a meeting
/// Markdown text body, replacing an existing block **in place** so editing a title or comment
/// never moves the attachment to the end of the transcript.
pub fn upsert_attachment_in_markdown_text(text: &str, att: &MeetingAttachment) -> String {
    let block = format_attachment_markdown(att);
    if att.relative_path.trim().is_empty() {
        return if text.trim().is_empty() {
            block
        } else {
            format!("{}\n\n{block}", text.trim_end())
        };
    }

    let target_link = format!("]({})", att.relative_path);
    let blocks: Vec<&str> = text.split("\n\n").collect();
    for (i, b) in blocks.iter().enumerate() {
        if b.contains(&target_link) && b.trim_start().starts_with("![") {
            let replace_start = if i > 0 && blocks[i - 1].trim_start().starts_with("> 📎") {
                i - 1
            } else {
                i
            };
            let mut out: Vec<String> = Vec::with_capacity(blocks.len());
            for blk in &blocks[..replace_start] {
                out.push((*blk).to_string());
            }
            out.push(block);
            for blk in &blocks[i + 1..] {
                out.push((*blk).to_string());
            }
            return out.join("\n\n");
        }
    }

    if text.trim().is_empty() {
        block
    } else {
        format!("{}\n\n{block}", text.trim_end())
    }
}

/// Removes an attachment's `> 📎 ...` and `![...](relative_path)` lines from a Markdown text body.
pub fn remove_attachment_from_markdown_text(text: &str, relative_path: &str) -> String {
    let target_link = format!("]({relative_path})");
    let blocks: Vec<&str> = text.split("\n\n").collect();
    let mut keep: Vec<bool> = vec![true; blocks.len()];

    for (i, block) in blocks.iter().enumerate() {
        if block.contains(&target_link) && block.trim_start().starts_with("![") {
            keep[i] = false;
            if i > 0 && blocks[i - 1].trim_start().starts_with("> 📎") {
                keep[i - 1] = false;
            }
        }
    }

    blocks
        .into_iter()
        .zip(keep)
        .filter_map(|(b, k)| k.then_some(b))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Extracted attachment block with its preceding speech-block index so default speech cleanup
/// runs purely on spoken turns + `> ★` bookmarks while attachment references are re-anchored
/// verbatim afterward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchoredAttachmentBlock {
    /// Number of non-attachment paragraphs that appeared before this attachment in the raw text.
    pub after_speech_blocks: usize,
    pub markdown: String,
}

/// Separates attachment blocks (`> 📎 ...` + `![...](...)`) from spoken transcript paragraphs
/// so external speech-cleanup helpers never rewrite or break image links or marker validation.
pub fn split_speech_and_attachments(raw_transcript: &str) -> (String, Vec<AnchoredAttachmentBlock>) {
    let blocks: Vec<&str> = raw_transcript
        .split("\n\n")
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .collect();
    let mut speech: Vec<&str> = Vec::new();
    let mut anchors: Vec<AnchoredAttachmentBlock> = Vec::new();
    let mut i = 0usize;
    while i < blocks.len() {
        let b = blocks[i];
        if b.starts_with("> 📎") {
            let mut combined = b.to_string();
            if i + 1 < blocks.len() && blocks[i + 1].starts_with("![") {
                combined.push_str("\n\n");
                combined.push_str(blocks[i + 1]);
                i += 1;
            }
            anchors.push(AnchoredAttachmentBlock {
                after_speech_blocks: speech.len(),
                markdown: combined,
            });
        } else if b.starts_with("![") && b.contains("_attachments/") {
            anchors.push(AnchoredAttachmentBlock {
                after_speech_blocks: speech.len(),
                markdown: b.to_string(),
            });
        } else {
            speech.push(b);
        }
        i += 1;
    }
    (speech.join("\n\n"), anchors)
}

/// Re-inserts anchored attachment Markdown blocks into a cleaned speech transcript at their
/// matching chronological paragraph positions.
pub fn reinsert_attachment_blocks(
    cleaned_speech: &str,
    anchors: &[AnchoredAttachmentBlock],
) -> String {
    if anchors.is_empty() {
        return cleaned_speech.trim().to_string();
    }
    let speech_blocks: Vec<&str> = cleaned_speech
        .split("\n\n")
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::with_capacity(speech_blocks.len() + anchors.len());
    let mut next_anchor = 0usize;

    for (idx, sb) in speech_blocks.iter().enumerate() {
        while next_anchor < anchors.len() && anchors[next_anchor].after_speech_blocks <= idx {
            out.push(anchors[next_anchor].markdown.clone());
            next_anchor += 1;
        }
        out.push((*sb).to_string());
    }
    while next_anchor < anchors.len() {
        out.push(anchors[next_anchor].markdown.clone());
        next_anchor += 1;
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_png(w: u32, h: u32, include_text_chunk: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        // IHDR
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&[8, 2, 0, 0, 0]);
        out.extend_from_slice(&[0, 0, 0, 0]); // dummy crc
        if include_text_chunk {
            let txt = b"GPS\0SecretLocation";
            out.extend_from_slice(&(txt.len() as u32).to_be_bytes());
            out.extend_from_slice(b"tEXt");
            out.extend_from_slice(txt);
            out.extend_from_slice(&[0, 0, 0, 0]);
        }
        // IEND
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IEND");
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    fn minimal_jpeg(w: u16, h: u16, include_exif: bool) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        if include_exif {
            let payload = b"Exif\0\0GPS_SECRET_DATA";
            out.extend_from_slice(&[0xFF, 0xE1]);
            out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
            out.extend_from_slice(payload);
        }
        // SOF0
        out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        // EOI
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    #[test]
    fn validates_png_jpeg_and_rejects_bad_formats_or_dimensions() {
        let png = minimal_png(640, 480, false);
        let info = validate_image_bytes(&png).unwrap();
        assert_eq!(info.format, ImageFormat::Png);
        assert_eq!((info.width, info.height), (640, 480));

        let jpg = minimal_jpeg(1920, 1080, true);
        let info = validate_image_bytes(&jpg).unwrap();
        assert_eq!(info.format, ImageFormat::Jpeg);
        assert_eq!((info.width, info.height), (1920, 1080));

        assert!(validate_image_bytes(b"not an image").is_err());
        assert!(validate_image_bytes(&minimal_png(4, 4, false)).is_err());
        assert!(validate_image_bytes(&minimal_png(20_000, 200, false)).is_err());
    }

    #[test]
    fn strips_exif_and_png_text_metadata() {
        let jpg = minimal_jpeg(800, 600, true);
        assert!(jpg.windows(10).any(|w| w == b"GPS_SECRET"));
        let clean_jpg = strip_metadata_pure_rust(&jpg, ImageFormat::Jpeg).unwrap();
        assert!(!clean_jpg.windows(10).any(|w| w == b"GPS_SECRET"));
        assert_eq!(validate_image_bytes(&clean_jpg).unwrap().width, 800);

        let png = minimal_png(320, 240, true);
        assert!(png.windows(6).any(|w| w == b"Secret"));
        let clean_png = strip_metadata_pure_rust(&png, ImageFormat::Png).unwrap();
        assert!(!clean_png.windows(6).any(|w| w == b"Secret"));
        assert_eq!(validate_image_bytes(&clean_png).unwrap().height, 240);
    }

    #[test]
    fn stores_attachment_metadata_and_roundtrips_markdown_anchors() {
        let dir = std::env::temp_dir().join(format!(
            "tiny-dictate-att-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let meeting_md = dir.join("2026-12-30_10-30-00_meeting.md");
        let att_dir = attachments_dir_for_meeting(&meeting_md);

        let png = minimal_png(800, 600, true);
        let att = store_attachment_bytes(
            &att_dir,
            &png,
            false,
            None,
            755.0,
            Some("sales.png"),
            Some("December sales presentation"),
            Some("Q4 slide"),
        )
        .unwrap();
        assert_eq!(att.filename, "attachment-001.png");
        assert_eq!(
            att.relative_path,
            "2026-12-30_10-30-00_meeting_attachments/attachment-001.png"
        );
        save_metadata(&att_dir, std::slice::from_ref(&att)).unwrap();
        let loaded = load_metadata(&att_dir).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, att.id);

        let md = format!(
            "**Matti:** Katsotaan myyntilukuja.\n\n{}\n\n**Anna:** Myynti kasvoi.",
            format_attachment_markdown(&att)
        );
        let (speech, anchors) = split_speech_and_attachments(&md);
        assert!(!speech.contains("📎"));
        assert!(!speech.contains("!["));
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].after_speech_blocks, 1);

        let reinserted = reinsert_attachment_blocks(
            "**Matti:** Katsotaan myyntilukuja.\n\n**Anna:** Myynti kasvoi!",
            &anchors,
        );
        assert!(reinserted.contains("> 📎 [12:35] December sales presentation — Q4 slide"));
        assert!(reinserted.contains(
            "![December sales presentation](2026-12-30_10-30-00_meeting_attachments/attachment-001.png)"
        ));

        // P2: Editing title/comment via upsert must replace the block IN PLACE (before Anna), not move it to the end!
        let mut edited_att = att.clone();
        edited_att.title = "Updated Q4 Sales".to_string();
        edited_att.comment = "Verified numbers".to_string();
        let upserted = upsert_attachment_in_markdown_text(&reinserted, &edited_att);
        let idx_matti = upserted.find("**Matti:**").unwrap();
        let idx_att = upserted.find("> 📎 [12:35] Updated Q4 Sales — Verified numbers").unwrap();
        let idx_anna = upserted.find("**Anna:**").unwrap();
        assert!(idx_matti < idx_att && idx_att < idx_anna, "upsert moved attachment out of place:\n{upserted}");

        let removed = remove_attachment_from_markdown_text(&upserted, &att.relative_path);
        assert!(!removed.contains("📎"));
        assert!(!removed.contains("attachment-001.png"));
        assert!(removed.contains("**Anna:** Myynti kasvoi!"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strips_webp_exif_xmp_and_preserves_jpeg_orientation_only() {
        // 1. WebP with VP8X (EXIF+XMP flags set), VP8L dummy payload, EXIF chunk, and XMP chunk.
        let mut webp = Vec::new();
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&0u32.to_le_bytes()); // placeholder RIFF size
        webp.extend_from_slice(b"WEBP");
        // VP8X chunk (10 bytes): flags = 0x08 (EXIF) | 0x04 (XMP) | 0x10 (Alpha), width=640, height=480
        webp.extend_from_slice(b"VP8X");
        webp.extend_from_slice(&10u32.to_le_bytes());
        let w_minus_1 = 639u32;
        let h_minus_1 = 479u32;
        webp.push(0x10 | 0x08 | 0x04);
        webp.extend_from_slice(&[0, 0, 0]);
        webp.extend_from_slice(&[(w_minus_1 & 0xFF) as u8, ((w_minus_1 >> 8) & 0xFF) as u8, ((w_minus_1 >> 16) & 0xFF) as u8]);
        webp.extend_from_slice(&[(h_minus_1 & 0xFF) as u8, ((h_minus_1 >> 8) & 0xFF) as u8, ((h_minus_1 >> 16) & 0xFF) as u8]);
        // EXIF chunk (odd length 11 -> padded to 12)
        let exif_data = b"GPS_WEBP_11";
        webp.extend_from_slice(b"EXIF");
        webp.extend_from_slice(&(exif_data.len() as u32).to_le_bytes());
        webp.extend_from_slice(exif_data);
        webp.push(0); // padding byte
        // XMP chunk (even length 12)
        let xmp_data = b"XMP_SECRET12";
        webp.extend_from_slice(b"XMP ");
        webp.extend_from_slice(&(xmp_data.len() as u32).to_le_bytes());
        webp.extend_from_slice(xmp_data);
        // Set RIFF size
        let orig_riff = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&orig_riff.to_le_bytes());

        let clean_webp = strip_metadata_pure_rust(&webp, ImageFormat::Webp).unwrap();
        assert!(!clean_webp.windows(8).any(|w| w == b"GPS_WEBP"));
        assert!(!clean_webp.windows(10).any(|w| w == b"XMP_SECRET"));
        assert!(!clean_webp.windows(4).any(|w| w == b"EXIF"));
        assert!(!clean_webp.windows(4).any(|w| w == b"XMP "));
        // VP8X flags: Alpha (0x10) kept, EXIF (0x08) and XMP (0x04) cleared!
        assert_eq!(clean_webp[20], 0x10);
        // RIFF size matches actual byte length - 8!
        let new_riff = u32::from_le_bytes([clean_webp[4], clean_webp[5], clean_webp[6], clean_webp[7]]) as usize;
        assert_eq!(new_riff, clean_webp.len() - 8);
        let winfo = validate_image_bytes(&clean_webp).unwrap();
        assert_eq!(winfo.format, ImageFormat::Webp);
        assert_eq!((winfo.width, winfo.height), (640, 480));

        // 1b. WebP with EXIF that is 1 byte short must be rejected cleanly (never keeping EXIF!).
        let mut trunc_webp = webp[..webp.len() - 1].to_vec();
        // Even if the RIFF header size were also shortened by 1 byte so only the trailing chunk is short:
        let trunc_riff = (trunc_webp.len() - 8) as u32;
        trunc_webp[4..8].copy_from_slice(&trunc_riff.to_le_bytes());
        let err_val = validate_image_bytes(&trunc_webp).unwrap_err();
        assert!(err_val.contains("truncated WebP"), "unexpected error: {err_val}");
        assert!(strip_metadata_pure_rust(&trunc_webp, ImageFormat::Webp).is_err());
        let tmp_dir = std::env::temp_dir().join(format!("td-trunc-webp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        assert!(store_attachment_bytes(&tmp_dir, &trunc_webp, false, None, 1.0, None, None, None).is_err());
        let _ = fs::remove_dir_all(&tmp_dir);

        // 2. JPEG with Orientation=6 + secret GPS/camera tag in APP1 EXIF:
        // pure-Rust scrubber must remove secret data while keeping a minimal EXIF with Orientation=6!
        let mut jpg = vec![0xFF, 0xD8];
        // Build an APP1 EXIF block containing Orientation=6 AND a trailing camera secret string
        let mut app1 = Vec::new();
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(b"II");
        app1.extend_from_slice(&42u16.to_le_bytes());
        app1.extend_from_slice(&8u32.to_le_bytes());
        app1.extend_from_slice(&1u16.to_le_bytes());
        app1.extend_from_slice(&0x0112u16.to_le_bytes());
        app1.extend_from_slice(&3u16.to_le_bytes());
        app1.extend_from_slice(&1u32.to_le_bytes());
        app1.extend_from_slice(&6u16.to_le_bytes());
        app1.extend_from_slice(&[0, 0]);
        app1.extend_from_slice(&0u32.to_le_bytes());
        app1.extend_from_slice(b"SECRET_CAMERA_GPS_COORD");
        jpg.extend_from_slice(&[0xFF, 0xE1]);
        jpg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(&app1);
        // SOF0 100x200 + EOI
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        jpg.extend_from_slice(&200u16.to_be_bytes());
        jpg.extend_from_slice(&100u16.to_be_bytes());
        jpg.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9]);

        assert!(jpg.windows(13).any(|w| w == b"SECRET_CAMERA"));
        assert_eq!(parse_jpeg_exif_orientation(&jpg), Some(6));
        let clean_jpg = strip_metadata_pure_rust(&jpg, ImageFormat::Jpeg).unwrap();
        assert!(!clean_jpg.windows(13).any(|w| w == b"SECRET_CAMERA"));
        assert_eq!(parse_jpeg_exif_orientation(&clean_jpg), Some(6));
        let jinfo = validate_image_bytes(&clean_jpg).unwrap();
        assert_eq!((jinfo.width, jinfo.height), (100, 200));
    }

    #[test]
    fn rejects_unsafe_attachment_filenames_in_remove_and_metadata_load() {
        assert!(is_safe_image_filename("attachment-001.png"));
        assert!(is_safe_image_filename("thumb-001.jpg"));
        assert!(!is_safe_image_filename("../notes.txt"));
        assert!(!is_safe_image_filename("../../notes.png"));
        assert!(!is_safe_image_filename("/etc/passwd.png"));
        assert!(!is_safe_image_filename("sub/img.png"));
        assert!(!is_safe_image_filename("notes.txt"));

        let root = std::env::temp_dir().join(format!("td-safe-fn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let att_dir = root.join("nested").join("meeting_attachments");
        fs::create_dir_all(&att_dir).unwrap();
        let outside_note = root.join("notes.txt");
        let outside_png = root.join("keep.png");
        fs::write(&outside_note, b"DO_NOT_DELETE").unwrap();
        fs::write(&outside_png, b"DO_NOT_DELETE_PNG").unwrap();

        let bad_att = MeetingAttachment {
            id: "bad".to_string(),
            timestamp_secs: 0.0,
            filename: "../../notes.txt".to_string(),
            thumbnail_filename: Some("../../keep.png".to_string()),
            relative_path: String::new(),
            original_filename: None,
            mime_type: "image/png".to_string(),
            width: 64,
            height: 64,
            size_bytes: 1,
            sha256: "x".to_string(),
            title: "Bad".to_string(),
            comment: String::new(),
            include_in_ai: true,
            status: AttachmentStatus::Pending,
            error: None,
            analysis: None,
            created_at_ms: 0,
        };
        remove_attachment_files(&att_dir, &bad_att);
        assert_eq!(fs::read(&outside_note).unwrap(), b"DO_NOT_DELETE");
        assert_eq!(fs::read(&outside_png).unwrap(), b"DO_NOT_DELETE_PNG");

        save_metadata(&att_dir, std::slice::from_ref(&bad_att)).unwrap();
        assert!(load_metadata(&att_dir).unwrap().is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fingerprint_changes_on_attachment_edit_or_toggle() {
        let dir = std::env::temp_dir().join(format!(
            "tiny-dictate-att-fp-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let png = minimal_png(200, 200, false);
        let mut att =
            store_attachment_bytes(&dir, &png, false, None, 10.0, None, Some("Slide 1"), None)
                .unwrap();
        let fp1 = attachments_fingerprint(std::slice::from_ref(&att));
        assert!(!fp1.is_empty());

        apply_patch(
            &mut att,
            &AttachmentPatch {
                analysis_extracted_text: Some("Target: 100 000 €".to_string()),
                ..Default::default()
            },
        );
        let fp2 = attachments_fingerprint(std::slice::from_ref(&att));
        assert_ne!(fp1, fp2);

        att.include_in_ai = false;
        let fp3 = attachments_fingerprint(std::slice::from_ref(&att));
        assert!(fp3.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
