//! Desktop capture (KDE Spectacle region, native kdialog picker, Wayland clipboard image),
//! private EXIF-transpose/strip + thumbnail generation, vision resizing, and portable
//! Android meeting bundle import.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use tiny_dictate_core::archive;
use tiny_dictate_core::attachments::{
    self, MeetingAttachment, ensure_private_dir, validate_image_bytes,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct PrivateTempDir(PathBuf);

impl PrivateTempDir {
    fn create(prefix: &str) -> Result<Self, String> {
        let base = std::env::var("XDG_RUNTIME_DIR")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let pid = std::process::id();
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("{prefix}-{pid}-{seq}"));
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed creating private temp dir {}: {e}", dir.display()))?;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Captures a rectangular screen region using KDE Spectacle without touching Spectacle's
/// normal screenshot history or leaving temporary files behind.
/// Returns `Ok(None)` if the user cancelled selection with Esc.
pub fn capture_spectacle_region() -> Result<Option<Vec<u8>>, String> {
    let td = PrivateTempDir::create("tiny-dictate-spectacle")?;
    let out_path = td.path().join("region.png");

    let status = Command::new("/usr/bin/spectacle")
        .args([
            "--new-instance",
            "--background",
            "--region",
            "--release-capture",
            "--nonotify",
            "--output",
        ])
        .arg(&out_path)
        .env("XDG_CONFIG_HOME", td.path())
        .env("XDG_STATE_HOME", td.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("failed launching KDE Spectacle: {e}"))?;

    if !out_path.is_file() {
        // Esc / user cancel typically exits 0, 1, or 2 without creating the output file.
        if matches!(status.code(), Some(0..=2)) {
            return Ok(None);
        }
        return Err(format!(
            "Spectacle could not capture a region (exit {status})."
        ));
    }

    let bytes = fs::read(&out_path)
        .map_err(|e| format!("failed reading Spectacle screenshot: {e}"))?;
    validate_image_bytes(&bytes)?;
    Ok(Some(bytes))
}

/// Opens KDE's native multi-file image picker (`kdialog`) for PNG, JPEG, and WebP files.
/// Returns an empty vector if the user cancels.
pub fn pick_image_files_kdialog() -> Result<Vec<PathBuf>, String> {
    let out = Command::new("/usr/bin/kdialog")
        .args([
            "--title",
            "Attach Meeting Images — Tiny Dictate",
            "--getopenfilename",
            "--multiple",
            "--separate-output",
            "",
            "Images (*.png *.jpg *.jpeg *.webp)",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("failed launching kdialog file picker: {e}"))?;

    if !out.status.success() {
        // User cancelled dialog (exit code 1).
        return Ok(Vec::new());
    }
    let paths: Vec<PathBuf> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    Ok(paths)
}

/// Reads an image (PNG, JPEG, or WebP) directly from the Wayland clipboard via `wl-clipboard-rs`.
pub fn read_clipboard_image() -> Result<(Vec<u8>, &'static str), String> {
    use wl_clipboard_rs::paste::{ClipboardType, MimeType, Seat, get_contents};

    for (mime, label) in [
        ("image/png", "clipboard.png"),
        ("image/jpeg", "clipboard.jpg"),
        ("image/webp", "clipboard.webp"),
    ] {
        if let Ok((mut pipe, _)) =
            get_contents(ClipboardType::Regular, Seat::Unspecified, MimeType::Specific(mime))
        {
            let mut bytes = Vec::new();
            if pipe.read_to_end(&mut bytes).is_ok() && !bytes.is_empty() {
                validate_image_bytes(&bytes)?;
                return Ok((bytes, label));
            }
        }
    }
    Err("No PNG, JPEG, or WebP image found in clipboard.".to_string())
}

/// `(prepared_bytes, optional_thumbnail_bytes, already_sanitized)`.
pub type PreparedArchiveImage = (Vec<u8>, Option<Vec<u8>>, bool);

/// Applies EXIF orientation, strips GPS/camera metadata, and generates a compact `<= 280px`
/// JPEG thumbnail using local Pillow if installed, falling back gracefully to pure-Rust
/// metadata stripping in `tiny-dictate-core`.
pub fn prepare_image_for_archive(raw_bytes: &[u8]) -> Result<PreparedArchiveImage, String> {
    let info = validate_image_bytes(raw_bytes)?;
    let td = PrivateTempDir::create("tiny-dictate-imgprep")?;
    let in_path = td.path().join(format!("in.{}", info.format.extension()));
    let out_path = td.path().join(format!("out.{}", info.format.extension()));
    let thumb_path = td.path().join("thumb.jpg");

    fs::write(&in_path, raw_bytes)
        .map_err(|e| format!("failed staging image for sanitization: {e}"))?;
    let _ = fs::set_permissions(&in_path, fs::Permissions::from_mode(0o600));

    let script = r#"
import sys
from PIL import Image, ImageOps
in_p, out_p, thumb_p, fmt = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
with Image.open(in_p) as im:
    im = ImageOps.exif_transpose(im)
    if fmt == 'JPEG':
        clean = im.convert('RGB')
        clean.save(out_p, format='JPEG', quality=92, optimize=True)
    elif fmt == 'WEBP':
        clean = im.convert('RGBA') if 'A' in im.getbands() else im.convert('RGB')
        clean.save(out_p, format='WEBP', quality=90)
    else:
        clean = im.convert('RGBA') if 'A' in im.getbands() else im.convert('RGB')
        clean.save(out_p, format='PNG', optimize=True)
    thumb = im.convert('RGB')
    thumb.thumbnail((280, 280))
    thumb.save(thumb_p, format='JPEG', quality=82)
"#;

    let pil_fmt = match info.format {
        attachments::ImageFormat::Png => "PNG",
        attachments::ImageFormat::Jpeg => "JPEG",
        attachments::ImageFormat::Webp => "WEBP",
    };

    let status = Command::new("/usr/bin/python3")
        .args(["-I", "-c", script])
        .arg(&in_path)
        .arg(&out_path)
        .arg(&thumb_path)
        .arg(pil_fmt)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if let Ok(st) = status
        && st.success()
        && let Ok(clean_bytes) = fs::read(&out_path)
        && validate_image_bytes(&clean_bytes).is_ok()
    {
        let thumb_bytes = fs::read(&thumb_path).ok().filter(|b| !b.is_empty());
        return Ok((clean_bytes, thumb_bytes, true));
    }

    // Pure-Rust fallback (strips EXIF/GPS/PNG text chunks without external Python deps).
    Ok((raw_bytes.to_vec(), None, false))
}

/// Prepares an archived image for local `Qwen3-VL-8B-Vision` inference, downscaling oversized
/// camera photos cleanly to `<= 1920px` on the long edge so they fit comfortably within the
/// router's 3072 image-token budget while preserving sharp OCR text.
pub fn prepare_image_for_vision(archived_path: &Path, mime_type: &str) -> Result<(Vec<u8>, String), String> {
    let raw = fs::read(archived_path)
        .map_err(|e| format!("failed reading archived attachment {}: {e}", archived_path.display()))?;
    let info = validate_image_bytes(&raw)?;
    const MAX_VISION_EDGE: u32 = 1920;
    if info.width <= MAX_VISION_EDGE && info.height <= MAX_VISION_EDGE && raw.len() <= 4 * 1024 * 1024 {
        return Ok((raw, mime_type.to_string()));
    }

    let td = PrivateTempDir::create("tiny-dictate-visprep")?;
    let out_path = td.path().join("vision.jpg");
    let script = r#"
import sys
from PIL import Image, ImageOps
in_p, out_p, max_edge = sys.argv[1], sys.argv[2], int(sys.argv[3])
with Image.open(in_p) as im:
    im = ImageOps.exif_transpose(im).convert('RGB')
    im.thumbnail((max_edge, max_edge))
    im.save(out_p, format='JPEG', quality=90, optimize=True)
"#;
    let status = Command::new("/usr/bin/python3")
        .args(["-I", "-c", script])
        .arg(archived_path)
        .arg(&out_path)
        .arg(MAX_VISION_EDGE.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if let Ok(st) = status
        && st.success()
        && let Ok(resized) = fs::read(&out_path)
        && !resized.is_empty()
    {
        return Ok((resized, "image/jpeg".to_string()));
    }

    Ok((raw, mime_type.to_string()))
}

/// Rewrites multiple `old -> new` Markdown link paths in a single left-to-right pass over the
/// original text so replaced text is never re-matched (preventing swaps like `002 -> 001` then
/// `001 -> 002` from colliding) and longer prefixes always take precedence over shorter ones.
fn rewrite_markdown_links_single_pass(md: &str, pairs: &[(String, String)]) -> String {
    let mut rules: Vec<(&str, &str)> = pairs
        .iter()
        .filter(|(old, new)| !old.is_empty() && old != new)
        .map(|(old, new)| (old.as_str(), new.as_str()))
        .collect();
    if rules.is_empty() {
        return md.to_string();
    }
    // Longest old path first so prefix overlaps match the full path first.
    rules.sort_by_key(|(old, _)| std::cmp::Reverse(old.len()));
    let mut deduped: Vec<(&str, &str)> = Vec::with_capacity(rules.len());
    for (old, new) in rules {
        if !deduped.iter().any(|(seen, _)| *seen == old) {
            deduped.push((old, new));
        }
    }

    let mut out = String::with_capacity(md.len());
    let mut i = 0usize;
    while i < md.len() {
        let rest = &md[i..];
        if let Some((old, new)) = deduped.iter().find(|(old, _)| rest.starts_with(*old)) {
            out.push_str(new);
            i += old.len();
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Securely imports a portable meeting bundle (`.zip` exported from Android or a folder
/// containing `<meeting>.md` + `<meeting>_attachments/`) into `archive_dir`.
/// Validates against zip-slip traversal and verifies every image via `validate_image_bytes`.
pub fn import_meeting_bundle(
    bundle_path: &Path,
    archive_dir: &Path,
) -> Result<(PathBuf, Option<PathBuf>, Vec<MeetingAttachment>, String), String> {
    if !bundle_path.exists() {
        return Err(format!("bundle not found: {}", bundle_path.display()));
    }
    fs::create_dir_all(archive_dir)
        .map_err(|e| format!("failed creating archive dir {}: {e}", archive_dir.display()))?;

    let td = PrivateTempDir::create("tiny-dictate-import")?;
    let extract_root = if bundle_path.is_dir() {
        bundle_path.to_path_buf()
    } else {
        // Safe Python zipfile extraction checking every member path against traversal/symlinks.
        let extract_script = r#"
import os, sys, zipfile
zip_p, dest = sys.argv[1], os.path.realpath(sys.argv[2])
with zipfile.ZipFile(zip_p, 'r') as zf:
    total = 0
    for info in zf.infolist():
        if info.is_dir():
            continue
        if (info.external_attr >> 16) & 0o120000 == 0o120000:
            raise RuntimeError('Refusing symlink in meeting bundle')
        total += info.file_size
        if total > 256 * 1024 * 1024:
            raise RuntimeError('Meeting bundle exceeds 256 MiB safety limit')
        rel = os.path.normpath(info.filename)
        if os.path.isabs(rel) or rel.startswith('..') or '/..' in rel:
            raise RuntimeError(f'Unsafe path in meeting bundle: {info.filename}')
        target = os.path.realpath(os.path.join(dest, rel))
        if not target.startswith(dest + os.sep):
            raise RuntimeError(f'Path escape in meeting bundle: {info.filename}')
        os.makedirs(os.path.dirname(target), exist_ok=True)
        with zf.open(info, 'r') as src, open(target, 'wb') as dst:
            dst.write(src.read())
"#;
        let out = Command::new("/usr/bin/python3")
            .args(["-I", "-c", extract_script])
            .arg(bundle_path)
            .arg(td.path())
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("failed running python3 bundle extractor: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("invalid meeting bundle: {}", err.trim()));
        }
        td.path().to_path_buf()
    };

    // Locate the meeting `.md` file at top level of the bundle (regular non-symlink file).
    let mut md_src: Option<PathBuf> = None;
    for entry in fs::read_dir(&extract_root)
        .map_err(|e| format!("failed reading bundle dir: {e}"))?
        .flatten()
    {
        let p = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&p)
            && !meta.file_type().is_symlink()
            && meta.file_type().is_file()
            && p.extension().and_then(|s| s.to_str()) == Some("md")
        {
            md_src = Some(p);
            break;
        }
    }
    let md_src = md_src.ok_or_else(|| "meeting bundle contains no .md transcript".to_string())?;
    let raw_md = fs::read_to_string(&md_src)
        .map_err(|e| format!("failed reading bundled markdown: {e}"))?;

    let orig_stem = md_src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("imported_meeting");
    let mut dest_stem = orig_stem.to_string();
    let mut dest_md = archive_dir.join(format!("{dest_stem}.md"));
    let mut n = 2usize;
    while dest_md.exists() {
        dest_stem = format!("{orig_stem}_imported_{n}");
        dest_md = archive_dir.join(format!("{dest_stem}.md"));
        n += 1;
    }

    let src_att_dir = attachments::attachments_dir_for_meeting(&md_src);
    let mut imported_atts = Vec::new();
    let mut final_md = raw_md.clone();
    let dest_att_dir = attachments::attachments_dir_for_meeting(&dest_md);

    let src_att_is_real_dir = fs::symlink_metadata(&src_att_dir)
        .map(|m| !m.file_type().is_symlink() && m.file_type().is_dir())
        .unwrap_or(false);
    if src_att_is_real_dir {
        let canon_src_dir = fs::canonicalize(&src_att_dir)
            .map_err(|e| format!("failed resolving bundle attachments dir: {e}"))?;
        let src_meta = attachments::load_metadata(&src_att_dir).unwrap_or_default();
        if !src_meta.is_empty() {
            ensure_private_dir(&dest_att_dir)?;
            let mut link_rewrites: Vec<(String, String)> = Vec::new();
            for att in src_meta {
                // Strict single-component image filename check; never trust bundle filenames for output.
                if !attachments::is_safe_image_filename(&att.filename) {
                    continue;
                }
                let src_img = src_att_dir.join(&att.filename);
                let Ok(lmeta) = fs::symlink_metadata(&src_img) else {
                    continue;
                };
                if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
                    continue;
                }
                let Ok(canon_img) = fs::canonicalize(&src_img) else {
                    continue;
                };
                if !canon_img.starts_with(&canon_src_dir) {
                    continue;
                }

                let raw_img = fs::read(&canon_img)
                    .map_err(|e| format!("failed reading bundled image {}: {e}", att.filename))?;
                let (clean_bytes, thumb_bytes, already_sanitized) =
                    prepare_image_for_archive(&raw_img)?;

                // Always allocate fresh archive filenames and rebuild id, relative_path, mime_type,
                // width, height, size_bytes, and sha256 strictly from the real sanitized bytes.
                let mut fresh = attachments::store_attachment_bytes(
                    &dest_att_dir,
                    &clean_bytes,
                    already_sanitized,
                    thumb_bytes.as_deref(),
                    att.timestamp_secs,
                    att.original_filename.as_deref(),
                    Some(&att.title),
                    Some(&att.comment),
                )?;
                fresh.include_in_ai = att.include_in_ai;
                if let Some(mut analysis) = att.analysis {
                    analysis.image_sha256 = fresh.sha256.clone();
                    fresh.analysis = Some(analysis);
                    fresh.status = attachments::AttachmentStatus::Analyzed;
                    fresh.error = None;
                }

                let old_rel = att.relative_path.trim();
                if !old_rel.is_empty() && old_rel != fresh.relative_path {
                    link_rewrites.push((old_rel.to_string(), fresh.relative_path.clone()));
                }
                imported_atts.push(fresh);
            }
            if !link_rewrites.is_empty() {
                final_md = rewrite_markdown_links_single_pass(&final_md, &link_rewrites);
            }
            if !imported_atts.is_empty() {
                attachments::save_metadata(&dest_att_dir, &imported_atts)?;
            } else {
                let _ = fs::remove_dir(&dest_att_dir);
            }
        }
    }

    archive::atomic_write_file(&dest_md, &final_md)?;

    let body = if let Some(rest) = final_md.strip_prefix("# Meeting") {
        rest.split_once("\n\n")
            .map(|(_, b)| b.trim().to_string())
            .unwrap_or_else(|| final_md.trim().to_string())
    } else {
        final_md.trim().to_string()
    };

    let att_dir_opt = (!imported_atts.is_empty()).then_some(dest_att_dir);
    Ok((dest_md, att_dir_opt, imported_atts, body))
}

/// Parses JSON output from `local-ai vision-status`.
/// Returns `Some(warning)` ONLY when `status == "limited"`; returns `None` for `"ok"`, `"unknown"`,
/// or invalid JSON.
pub fn parse_vision_status_json(raw: &[u8]) -> Option<String> {
    let val: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let status = val.get("status").and_then(|v| v.as_str())?;
    if status != "limited" {
        return None;
    }
    let warn = val
        .get("warning")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            "GPU VRAM is currently limited — local Qwen3-VL vision analysis may run slower."
                .to_string()
        });
    Some(warn)
}

/// Optional non-blocking VRAM readiness probe via `~/.local/bin/local-ai vision-status`.
/// Returns `Some(warning)` ONLY when the command succeeds and reports JSON `status == "limited"`.
/// Returns `None` for `"ok"`, `"unknown"`, missing binary, non-zero exit, or parse error.
pub fn check_local_vision_status() -> Option<String> {
    let bin = std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local/bin/local-ai"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("local-ai"));

    let out = Command::new(&bin)
        .arg("vision-status")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_vision_status_json(&out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_exif_rotated_jpeg_strips_metadata_and_imports_bundle_safely() {
        let td = PrivateTempDir::create("td-att-io-test").unwrap();
        let src_jpg = td.path().join("rotated.jpg");
        // Create an EXIF-rotated (Orientation=6) 200x100 JPEG with camera EXIF metadata using Pillow if available.
        let mk = Command::new("/usr/bin/python3")
            .args([
                "-I",
                "-c",
                r#"
import sys
from PIL import Image
im = Image.new("RGB", (200, 100), (40, 80, 120))
rot = im.rotate(90, expand=True)
exif = rot.getexif()
exif[274] = 6
exif[271] = "SecretCameraMake"
rot.save(sys.argv[1], format="JPEG", exif=exif)
"#,
            ])
            .arg(&src_jpg)
            .status();

        if let Ok(st) = mk
            && st.success()
        {
            let raw = fs::read(&src_jpg).unwrap();
            assert!(raw.windows(16).any(|w| w == b"SecretCameraMake"));
            // Pure-Rust scrubber must strip SecretCameraMake while keeping Orientation=6 readable by Pillow!
            let pure_clean =
                attachments::strip_metadata_pure_rust(&raw, attachments::ImageFormat::Jpeg)
                    .unwrap();
            assert!(!pure_clean.windows(16).any(|w| w == b"SecretCameraMake"));
            assert_eq!(attachments::parse_jpeg_exif_orientation(&pure_clean), Some(6));
            let pure_path = td.path().join("pure_clean.jpg");
            fs::write(&pure_path, &pure_clean).unwrap();
            let pil_check = Command::new("/usr/bin/python3")
                .args([
                    "-I",
                    "-c",
                    "import sys; from PIL import Image, ImageOps; im = Image.open(sys.argv[1]); assert im.getexif().get(274) == 6; assert ImageOps.exif_transpose(im).size == (200, 100)",
                ])
                .arg(&pure_path)
                .status()
                .unwrap();
            assert!(pil_check.success());

            let (prepared, thumb, sanitized) = prepare_image_for_archive(&raw).unwrap();
            assert!(sanitized);
            assert!(thumb.is_some());
            assert!(!prepared.windows(16).any(|w| w == b"SecretCameraMake"));
            // After EXIF transpose, 100x200 rotated raw pixels become upright 200x100!
            let info = validate_image_bytes(&prepared).unwrap();
            assert_eq!((info.width, info.height), (200, 100));

            // Create a valid portable meeting bundle (.zip) and verify safe import.
            let bundle_zip = td.path().join("mobile_meeting_bundle.zip");
            let archive_dir = td.path().join("archive");
            let att_dir = td.path().join("2026-12-30_10-30-00_meeting_attachments");
            let att = attachments::store_attachment_bytes(
                &att_dir,
                &prepared,
                true,
                thumb.as_deref(),
                65.0,
                Some("slide.jpg"),
                Some("Sales slide"),
                None,
            )
            .unwrap();
            attachments::save_metadata(&att_dir, std::slice::from_ref(&att)).unwrap();
            let md_path = td.path().join("2026-12-30_10-30-00_meeting.md");
            fs::write(
                &md_path,
                format!(
                    "# Meeting — 2026-12-30 10:30:00\n\n**Matti:** Moi.\n\n{}\n",
                    attachments::format_attachment_markdown(&att)
                ),
            )
            .unwrap();

            let zip_st = Command::new("/usr/bin/python3")
                .args([
                    "-I",
                    "-c",
                    r#"
import os, sys, zipfile
zip_p, md_p, att_d = sys.argv[1], sys.argv[2], sys.argv[3]
with zipfile.ZipFile(zip_p, "w") as zf:
    zf.write(md_p, os.path.basename(md_p))
    dn = os.path.basename(att_d)
    for fn in os.listdir(att_d):
        zf.write(os.path.join(att_d, fn), f"{dn}/{fn}")
"#,
                ])
                .arg(&bundle_zip)
                .arg(&md_path)
                .arg(&att_dir)
                .status()
                .unwrap();
            assert!(zip_st.success());

            let (imp_md, imp_att_dir, imp_atts, imp_body) =
                import_meeting_bundle(&bundle_zip, &archive_dir).unwrap();
            assert!(imp_md.exists());
            assert!(imp_att_dir.unwrap().is_dir());
            assert_eq!(imp_atts.len(), 1);
            assert!(imp_body.contains("Sales slide"));

            // Also verify zip-slip traversal bundle is rejected!
            let evil_zip = td.path().join("evil.zip");
            let evil_st = Command::new("/usr/bin/python3")
                .args([
                    "-I",
                    "-c",
                    r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as zf:
    zf.writestr("../escape.txt", "pwned")
"#,
                ])
                .arg(&evil_zip)
                .status()
                .unwrap();
            assert!(evil_st.success());
            assert!(import_meeting_bundle(&evil_zip, &archive_dir).is_err());
        }
    }

    #[test]
    fn bundle_import_blocks_absolute_traversal_thumbnail_and_symlink_attacks() {
        let td = PrivateTempDir::create("td-p0-traversal").unwrap();
        let outside_dir = td.path().join("outside");
        fs::create_dir_all(&outside_dir).unwrap();

        // Build valid minimal PNG bytes so an absolute/symlink target is a real image outside the archive.
        let mut valid_png = Vec::new();
        valid_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        valid_png.extend_from_slice(&13u32.to_be_bytes());
        valid_png.extend_from_slice(b"IHDR");
        valid_png.extend_from_slice(&64u32.to_be_bytes());
        valid_png.extend_from_slice(&64u32.to_be_bytes());
        valid_png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        valid_png.extend_from_slice(&0u32.to_be_bytes());
        valid_png.extend_from_slice(b"IEND");
        valid_png.extend_from_slice(&[0, 0, 0, 0]);

        let outside_abs_img = outside_dir.join("victim_abs.png");
        let outside_rel_img = outside_dir.join("victim_rel.png");
        let outside_thumb = outside_dir.join("victim_thumb.jpg");
        let outside_symlink_target = outside_dir.join("victim_sym.png");
        let mut abs_bytes = valid_png.clone();
        abs_bytes.extend_from_slice(b"ABS_SENTINEL");
        let rel_bytes = b"REL_SENTINEL_NOTES".to_vec();
        let thumb_bytes = b"THUMB_SENTINEL_NOTES".to_vec();
        let mut sym_bytes = valid_png.clone();
        sym_bytes.extend_from_slice(b"SYM_SENTINEL");
        fs::write(&outside_abs_img, &abs_bytes).unwrap();
        fs::write(&outside_rel_img, &rel_bytes).unwrap();
        fs::write(&outside_thumb, &thumb_bytes).unwrap();
        fs::write(&outside_symlink_target, &sym_bytes).unwrap();

        // Build a folder bundle containing:
        // 1) absolute filename -> outside_abs_img
        // 2) ../ filename -> outside_rel_img
        // 3) safe filename + ../ thumbnail_filename -> outside_thumb + analysis with stale sha256 + empty relative_path
        // 4) symlink filename inside bundle_attachments -> outside_symlink_target
        let bundle_dir = td.path().join("folder_bundle");
        let bundle_att_dir = bundle_dir.join("2026-12-30_11-00-00_meeting_attachments");
        fs::create_dir_all(&bundle_att_dir).unwrap();
        fs::write(bundle_att_dir.join("good.png"), &valid_png).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_symlink_target, bundle_att_dir.join("link.png"))
            .unwrap();

        let md_content = "# Meeting — 2026-12-30 11:00:00\n\n**Matti:** Hei.\n";
        fs::write(bundle_dir.join("2026-12-30_11-00-00_meeting.md"), md_content).unwrap();

        let meta_json = serde_json::json!({
            "schema_version": 1,
            "attachments": [
                {
                    "id": "evil-abs",
                    "timestamp_secs": 10.0,
                    "filename": outside_abs_img.to_string_lossy(),
                    "thumbnail_filename": null,
                    "relative_path": "",
                    "mime_type": "image/png",
                    "width": 64,
                    "height": 64,
                    "size_bytes": 1,
                    "sha256": "fake",
                    "title": "Abs",
                    "comment": "",
                    "include_in_ai": true,
                    "status": "pending",
                    "created_at_ms": 1
                },
                {
                    "id": "evil-rel",
                    "timestamp_secs": 20.0,
                    "filename": "../../outside/victim_rel.png",
                    "thumbnail_filename": null,
                    "relative_path": "",
                    "mime_type": "image/png",
                    "width": 64,
                    "height": 64,
                    "size_bytes": 1,
                    "sha256": "fake",
                    "title": "Rel",
                    "comment": "",
                    "include_in_ai": true,
                    "status": "pending",
                    "created_at_ms": 2
                },
                {
                    "id": "evil-thumb-on-good",
                    "timestamp_secs": 30.0,
                    "filename": "good.png",
                    "thumbnail_filename": "../../outside/victim_thumb.jpg",
                    "relative_path": "",
                    "mime_type": "image/jpeg",
                    "width": 9999,
                    "height": 9999,
                    "size_bytes": 1,
                    "sha256": "stale-hash",
                    "title": "Good Slide",
                    "comment": "Keep me",
                    "include_in_ai": true,
                    "status": "analyzed",
                    "analysis": {
                        "content_type": "presentation_slide",
                        "summary": "Valid summary",
                        "extracted_text": "Hello",
                        "visual_observations": [],
                        "uncertainty": [],
                        "model_id": "Qwen3-VL-8B-Vision",
                        "prompt_version": "v2",
                        "image_sha256": "stale-hash",
                        "analyzed_at_ms": 1,
                        "user_edited": false
                    },
                    "created_at_ms": 3
                },
                {
                    "id": "evil-symlink",
                    "timestamp_secs": 40.0,
                    "filename": "link.png",
                    "thumbnail_filename": null,
                    "relative_path": "",
                    "mime_type": "image/png",
                    "width": 64,
                    "height": 64,
                    "size_bytes": 1,
                    "sha256": "fake",
                    "title": "Symlink",
                    "comment": "",
                    "include_in_ai": true,
                    "status": "pending",
                    "created_at_ms": 4
                }
            ]
        });
        fs::write(
            bundle_att_dir.join("metadata.json"),
            serde_json::to_string_pretty(&meta_json).unwrap(),
        )
        .unwrap();

        let archive_dir = td.path().join("archive");
        let (imp_md, imp_att_dir, imp_atts, imp_body) =
            import_meeting_bundle(&bundle_dir, &archive_dir).unwrap();
        assert!(imp_md.exists());
        let imp_att_dir = imp_att_dir.expect("good attachment should still import");
        // Only the safe regular image should be imported; abs, ../, and symlink must be skipped!
        assert_eq!(imp_atts.len(), 1);
        let imported = &imp_atts[0];
        // Fresh filename & rebuilt fields from real bytes (never reusing "good.png" or spoofed width/mime/id!)
        assert_eq!(imported.filename, "attachment-001.png");
        assert_ne!(imported.id, "evil-thumb-on-good");
        assert_eq!(imported.mime_type, "image/png");
        assert_eq!((imported.width, imported.height), (64, 64));
        assert_eq!(imported.title, "Good Slide");
        assert_eq!(imported.comment, "Keep me");
        assert_eq!(imported.timestamp_secs, 30.0);
        // Analysis image_sha256 updated to match newly computed sha256!
        assert_eq!(
            imported.analysis.as_ref().unwrap().image_sha256,
            imported.sha256
        );
        // Empty old relative_path must NOT have corrupted Markdown body!
        assert_eq!(imp_body, "**Matti:** Hei.");

        // Every file outside the archive must be byte-identical after import.
        assert_eq!(fs::read(&outside_abs_img).unwrap(), abs_bytes);
        assert_eq!(fs::read(&outside_rel_img).unwrap(), rel_bytes);
        assert_eq!(fs::read(&outside_thumb).unwrap(), thumb_bytes);
        assert_eq!(fs::read(&outside_symlink_target).unwrap(), sym_bytes);

        // Remove the imported attachment AND simulate removing a crafted traversal attachment:
        attachments::remove_attachment_files(&imp_att_dir, imported);
        let mut crafted = imported.clone();
        crafted.filename = "../../outside/victim_rel.png".to_string();
        crafted.thumbnail_filename = Some("../../outside/victim_thumb.jpg".to_string());
        attachments::remove_attachment_files(&imp_att_dir, &crafted);
        crafted.filename = outside_abs_img.to_string_lossy().into_owned();
        attachments::remove_attachment_files(&imp_att_dir, &crafted);

        // Every outside file MUST STILL be byte-identical after Remove!
        assert_eq!(fs::read(&outside_abs_img).unwrap(), abs_bytes);
        assert_eq!(fs::read(&outside_rel_img).unwrap(), rel_bytes);
        assert_eq!(fs::read(&outside_thumb).unwrap(), thumb_bytes);
        assert_eq!(fs::read(&outside_symlink_target).unwrap(), sym_bytes);
    }

    #[test]
    fn bundle_import_rewrites_swapped_and_prefixed_links_without_collision_and_rejects_truncated_webp() {
        let td = PrivateTempDir::create("td-link-swap").unwrap();

        let make_png = |w: u32, h: u32| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
            out.extend_from_slice(&13u32.to_be_bytes());
            out.extend_from_slice(b"IHDR");
            out.extend_from_slice(&w.to_be_bytes());
            out.extend_from_slice(&h.to_be_bytes());
            out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(b"IEND");
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        };

        // Repro: metadata order has green=attachment-002.png (32x32) FIRST and blue=attachment-001.png (64x64) SECOND.
        // After import, green becomes attachment-001.png and blue becomes attachment-002.png.
        let bundle_dir = td.path().join("swap_bundle");
        let att_dn = "2026-12-30_12-00-00_meeting_attachments";
        let bundle_att_dir = bundle_dir.join(att_dn);
        fs::create_dir_all(&bundle_att_dir).unwrap();
        fs::write(bundle_att_dir.join("attachment-002.png"), make_png(32, 32)).unwrap();
        fs::write(bundle_att_dir.join("attachment-001.png"), make_png(64, 64)).unwrap();

        let md = format!(
            "# Meeting — 2026-12-30 12:00:00\n\n\
             > 📎 [00:10] Green\n\n\
             ![Green]({att_dn}/attachment-002.png)\n\n\
             > 📎 [00:20] Blue\n\n\
             ![Blue]({att_dn}/attachment-001.png)\n"
        );
        fs::write(bundle_dir.join("2026-12-30_12-00-00_meeting.md"), &md).unwrap();

        let meta_json = serde_json::json!({
            "schema_version": 1,
            "attachments": [
                {
                    "id": "att-green",
                    "timestamp_secs": 10.0,
                    "filename": "attachment-002.png",
                    "thumbnail_filename": null,
                    "relative_path": format!("{att_dn}/attachment-002.png"),
                    "mime_type": "image/png",
                    "width": 32,
                    "height": 32,
                    "size_bytes": 45,
                    "sha256": "g",
                    "title": "Green",
                    "comment": "",
                    "include_in_ai": true,
                    "status": "pending",
                    "created_at_ms": 1
                },
                {
                    "id": "att-blue",
                    "timestamp_secs": 20.0,
                    "filename": "attachment-001.png",
                    "thumbnail_filename": null,
                    "relative_path": format!("{att_dn}/attachment-001.png"),
                    "mime_type": "image/png",
                    "width": 64,
                    "height": 64,
                    "size_bytes": 45,
                    "sha256": "b",
                    "title": "Blue",
                    "comment": "",
                    "include_in_ai": true,
                    "status": "pending",
                    "created_at_ms": 2
                }
            ]
        });
        fs::write(
            bundle_att_dir.join("metadata.json"),
            serde_json::to_string_pretty(&meta_json).unwrap(),
        )
        .unwrap();

        let archive_dir = td.path().join("archive");
        let (_imp_md, imp_att_dir, imp_atts, imp_body) =
            import_meeting_bundle(&bundle_dir, &archive_dir).unwrap();
        let imp_att_dir = imp_att_dir.unwrap();
        assert_eq!(imp_atts.len(), 2);
        assert_eq!(imp_atts[0].title, "Green");
        assert_eq!(imp_atts[0].filename, "attachment-001.png");
        assert_eq!((imp_atts[0].width, imp_atts[0].height), (32, 32));
        assert_eq!(imp_atts[1].title, "Blue");
        assert_eq!(imp_atts[1].filename, "attachment-002.png");
        assert_eq!((imp_atts[1].width, imp_atts[1].height), (64, 64));

        // Green MUST point to attachment-001.png and Blue MUST point to attachment-002.png!
        assert!(
            imp_body.contains(&format!("![Green]({})", imp_atts[0].relative_path)),
            "Green link collided:\n{imp_body}"
        );
        assert!(
            imp_body.contains(&format!("![Blue]({})", imp_atts[1].relative_path)),
            "Blue link collided:\n{imp_body}"
        );
        let green_info =
            validate_image_bytes(&fs::read(imp_att_dir.join("attachment-001.png")).unwrap())
                .unwrap();
        let blue_info =
            validate_image_bytes(&fs::read(imp_att_dir.join("attachment-002.png")).unwrap())
                .unwrap();
        assert_eq!((green_info.width, green_info.height), (32, 32));
        assert_eq!((blue_info.width, blue_info.height), (64, 64));

        // Prefix-overlap check: longer old path must win over shorter prefix.
        let prefixed = rewrite_markdown_links_single_pass(
            "![A](d/a.png) ![B](d/a.png.webp)",
            &[
                ("d/a.png".to_string(), "d/new1.png".to_string()),
                ("d/a.png.webp".to_string(), "d/new2.webp".to_string()),
            ],
        );
        assert_eq!(prefixed, "![A](d/new1.png) ![B](d/new2.webp)");

        // Truncated WebP with EXIF (1 byte short) must be rejected cleanly during bundle import!
        let bad_bundle = td.path().join("bad_webp_bundle");
        let bad_att_dir = bad_bundle.join("2026-12-30_12-05-00_meeting_attachments");
        fs::create_dir_all(&bad_att_dir).unwrap();
        let mut webp = Vec::new();
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&0u32.to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(b"VP8X");
        webp.extend_from_slice(&10u32.to_le_bytes());
        webp.extend_from_slice(&[0x08, 0, 0, 0, 63, 0, 0, 63, 0, 0]);
        let exif = b"GPS_DO_NOT_KEEP!";
        webp.extend_from_slice(b"EXIF");
        webp.extend_from_slice(&(exif.len() as u32).to_le_bytes());
        webp.extend_from_slice(exif);
        // Drop the last byte so the EXIF chunk is 1 byte short!
        webp.pop();
        let rlen = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&rlen.to_le_bytes());
        fs::write(bad_att_dir.join("trunc.webp"), &webp).unwrap();
        fs::write(
            bad_bundle.join("2026-12-30_12-05-00_meeting.md"),
            "# Meeting — 2026-12-30 12:05:00\n\n**Matti:** Test.\n",
        )
        .unwrap();
        let bad_meta = serde_json::json!({
            "schema_version": 1,
            "attachments": [{
                "id": "att-w",
                "timestamp_secs": 5.0,
                "filename": "trunc.webp",
                "thumbnail_filename": null,
                "relative_path": "2026-12-30_12-05-00_meeting_attachments/trunc.webp",
                "mime_type": "image/webp",
                "width": 64,
                "height": 64,
                "size_bytes": webp.len(),
                "sha256": "w",
                "title": "Truncated WebP",
                "comment": "",
                "include_in_ai": true,
                "status": "pending",
                "created_at_ms": 1
            }]
        });
        fs::write(
            bad_att_dir.join("metadata.json"),
            serde_json::to_string_pretty(&bad_meta).unwrap(),
        )
        .unwrap();
        let err = import_meeting_bundle(&bad_bundle, &archive_dir).unwrap_err();
        assert!(err.contains("truncated WebP"), "unexpected error: {err}");
    }

    #[test]
    fn parses_local_ai_vision_status_non_blockingly() {
        assert!(parse_vision_status_json(br#"{"schema_version":1,"status":"ok","warning":null}"#).is_none());
        assert!(parse_vision_status_json(br#"{"schema_version":1,"status":"unknown"}"#).is_none());
        assert!(parse_vision_status_json(b"not json").is_none());
        let lim = parse_vision_status_json(
            br#"{"schema_version":1,"status":"limited","warning":"Only 4 GiB VRAM free"}"#,
        );
        assert_eq!(lim.as_deref(), Some("Only 4 GiB VRAM free"));
        let lim_default = parse_vision_status_json(br#"{"schema_version":1,"status":"limited","warning":null}"#);
        assert!(lim_default.is_some());
    }
}
