//! Clean C-ABI bridge exposing `tiny_dictate_core::meeting::MeetingEngine` to Android (via
//! `jni_bridge.c`), iOS/Swift, or any native host.
//!
//! # Safety Contract (all `pub unsafe extern "C" fn td_*` functions)
//! - `handle` must be either null (returns an error JSON string or no-ops) or a live pointer
//!   previously returned by [`td_engine_new`] and not yet passed to [`td_engine_free`].
//! - All `*const c_char` inputs must be either null or valid NUL-terminated standard UTF-8 C
//!   strings (passed via JNI `byte[]`, never Modified UTF-8) valid for the duration of the call.
//! - PCM `samples` pointers must be valid for `len` contiguous `i16` values (or null / `len == 0`).
//! - All returned `*mut c_char` strings are heap-allocated standard UTF-8 JSON C strings
//!   (`{"ok": ...}` or `{"error": "..."}`) that the caller must free exactly once with
//!   [`td_free_string`].

#![allow(clippy::missing_safety_doc)]

use serde::Serialize;
use std::ffi::{CStr, CString, c_char};
use std::path::PathBuf;
use std::slice;
use tiny_dictate_core::meeting::MeetingEngine;

/// Opaque handle owned by Android / native host.
pub struct TdHandle {
    engine: MeetingEngine,
}

#[derive(Serialize)]
struct OkEnvelope<T: Serialize> {
    ok: T,
}

#[derive(Serialize)]
struct ErrEnvelope {
    error: String,
}

fn to_c_json<T: Serialize>(res: Result<T, String>) -> *mut c_char {
    let json = match res {
        Ok(val) => serde_json::to_string(&OkEnvelope { ok: val })
            .unwrap_or_else(|e| format!(r#"{{"error":"serialize error: {e}"}}"#)),
        Err(error) => serde_json::to_string(&ErrEnvelope { error })
            .unwrap_or_else(|_| r#"{"error":"unknown error"}"#.to_string()),
    };
    CString::new(json)
        .unwrap_or_else(|_| CString::new(r#"{"error":"nul byte in json"}"#).unwrap())
        .into_raw()
}

unsafe fn cstr_to_string(ptr: *const c_char) -> Result<String, String> {
    if ptr.is_null() {
        return Err("null string pointer".to_string());
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map(str::to_string)
        .map_err(|e| format!("invalid utf-8: {e}"))
}

/// Frees any C string returned by `td_*` functions.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

/// Creates a new `MeetingEngine` handle (`null` on error).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_engine_new(
    data_dir: *const c_char,
    models_dir: *const c_char,
) -> *mut TdHandle {
    let Ok(data) = (unsafe { cstr_to_string(data_dir) }) else {
        return std::ptr::null_mut();
    };
    let Ok(models) = (unsafe { cstr_to_string(models_dir) }) else {
        return std::ptr::null_mut();
    };
    match MeetingEngine::new(PathBuf::from(data), PathBuf::from(models)) {
        Ok(engine) => Box::into_raw(Box::new(TdHandle { engine })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Destroys a `MeetingEngine` handle and cleanly joins its worker thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_engine_free(handle: *mut TdHandle) {
    if !handle.is_null() {
        unsafe {
            let _ = Box::from_raw(handle);
        }
    }
}

/// Returns the full `MeetingSnapshot` JSON (cheap, never blocks on inference).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_get_snapshot(handle: *mut TdHandle) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(Ok(h.engine.snapshot()))
}

/// Returns the compact `LiveMeetingState` JSON for high-frequency live polling without
/// serializing history, catalog, or voiceprint lists.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_get_live_state(handle: *mut TdHandle) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(Ok(h.engine.live_state()))
}

/// Reloads speech/VAD/LID/speaker models from `models_dir` after downloading new packs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_reload_models(handle: *mut TdHandle) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(h.engine.reload_models().map(|()| true))
}

/// Starts a live meeting recording. Pass null or empty string for `lang_override` to use current mode.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_start_meeting(
    handle: *mut TdHandle,
    lang_override: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let lang = if lang_override.is_null() {
        None
    } else {
        unsafe { cstr_to_string(lang_override) }
            .ok()
            .filter(|s| !s.trim().is_empty())
    };
    to_c_json(h.engine.start_meeting(lang).map(|()| true))
}

/// Pushes a 16 kHz mono signed-16-bit PCM chunk (direct from Android `AudioRecord`) into the worker.
/// Non-blocking; returns immediately.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_push_pcm_i16(
    handle: *mut TdHandle,
    samples: *const i16,
    len: usize,
) {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    if samples.is_null() || len == 0 {
        return;
    }
    let slice_i16 = unsafe { slice::from_raw_parts(samples, len) };
    let f32_pcm: Vec<f32> = slice_i16.iter().map(|&s| s as f32 / 32768.0).collect();
    h.engine.push_pcm(f32_pcm);
}

/// Inserts a live timestamped bookmark (`> ★ [MM:SS] note`) into the active meeting.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_add_bookmark(
    handle: *mut TdHandle,
    note: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let text = if note.is_null() {
        String::new()
    } else {
        match unsafe { cstr_to_string(note) } {
            Ok(s) => s,
            Err(e) => return to_c_json::<()>(Err(e)),
        }
    };
    to_c_json(h.engine.add_bookmark(text))
}

/// Stops the live meeting, finalizes Markdown on disk, and returns the `HistoryEntry` (or `null`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_stop_meeting(handle: *mut TdHandle) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(h.engine.stop_meeting())
}

/// Cancels the active meeting without saving and discards its live file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_cancel_meeting(handle: *mut TdHandle) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(h.engine.cancel_meeting().map(|()| true))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_set_language_mode(
    handle: *mut TdHandle,
    mode: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = unsafe { cstr_to_string(mode) }.and_then(|m| h.engine.set_language_mode(m));
    to_c_json(res.map(|()| true))
}

/// Sets active languages from a JSON array string (e.g. `["fi","en"]`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_set_active_languages(
    handle: *mut TdHandle,
    langs_json: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = unsafe { cstr_to_string(langs_json) }
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).map_err(|e| format!("bad json: {e}")))
        .and_then(|langs| h.engine.set_active_languages(langs));
    to_c_json(res.map(|()| true))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_set_diarization(
    handle: *mut TdHandle,
    enabled: bool,
    threshold: f32,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let thresh = if threshold > 0.0 {
        Some(threshold)
    } else {
        None
    };
    to_c_json(h.engine.set_diarization(enabled, thresh).map(|()| true))
}

/// Sets boosted vocabulary phrases from a JSON array string (e.g. `["Melvor Idle","Klipper"]`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_set_vocabulary(
    handle: *mut TdHandle,
    phrases_json: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = unsafe { cstr_to_string(phrases_json) }
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).map_err(|e| format!("bad json: {e}")))
        .and_then(|p| h.engine.set_vocabulary(p));
    to_c_json(res.map(|()| true))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_set_ai_prompt(
    handle: *mut TdHandle,
    template: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = unsafe { cstr_to_string(template) }.and_then(|t| h.engine.set_ai_prompt(t));
    to_c_json(res.map(|()| true))
}

/// Enrolls a permanent named voiceprint from a ~5-second 16 kHz mono i16 PCM buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_enroll_voice_i16(
    handle: *mut TdHandle,
    name: *const c_char,
    samples: *const i16,
    len: usize,
) -> *mut c_char {
    unsafe { td_enroll_voice_scoped_i16(handle, name, samples, len, false) }
}

/// Enrolls a named voiceprint from a ~5-second 16 kHz mono i16 PCM buffer.
/// When `temporary == true`, the voiceprint is kept in RAM for the next meeting only (Pre-Meeting Roll Call)
/// and cleared automatically when that meeting finishes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_enroll_voice_scoped_i16(
    handle: *mut TdHandle,
    name: *const c_char,
    samples: *const i16,
    len: usize,
    temporary: bool,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    if samples.is_null() || len == 0 {
        return to_c_json::<()>(Err("empty audio buffer".to_string()));
    }
    let slice_i16 = unsafe { slice::from_raw_parts(samples, len) };
    let f32_pcm: Vec<f32> = slice_i16.iter().map(|&s| s as f32 / 32768.0).collect();
    let res = unsafe { cstr_to_string(name) }
        .and_then(|n| h.engine.enroll_voice_with_scope(n, f32_pcm, temporary));
    to_c_json(res)
}

/// Clears any temporary Pre-Meeting Roll Call voiceprints queued for the next meeting.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_clear_temp_voices(handle: *mut TdHandle) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(h.engine.clear_temp_voices().map(|()| true))
}

/// Validates and atomically imports a `voices.json` payload (supporting both `embeddings`
/// and legacy `embedding` formats) directly inside Rust so schemas cannot drift.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_import_voices_json(
    handle: *mut TdHandle,
    raw_json: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = unsafe { cstr_to_string(raw_json) }.and_then(|s| h.engine.import_voices_json(s));
    to_c_json(res)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_delete_voice(
    handle: *mut TdHandle,
    name: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = unsafe { cstr_to_string(name) }.and_then(|n| h.engine.delete_voice(n));
    to_c_json(res)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_rename_speaker(
    handle: *mut TdHandle,
    id: u64,
    from: *const c_char,
    to: *const c_char,
    learn_voice: bool,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = (|| {
        let f = unsafe { cstr_to_string(from) }?;
        let t = unsafe { cstr_to_string(to) }?;
        h.engine.rename_speaker(id, f, t, learn_voice)
    })();
    to_c_json(res)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_build_ai_prompt(handle: *mut TdHandle, id: u64) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(h.engine.build_ai_prompt(id))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_delete_meeting(
    handle: *mut TdHandle,
    id: u64,
    delete_file: bool,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    to_c_json(h.engine.delete_meeting(id, delete_file).map(|()| true))
}

/// Attaches a validated image file (PNG/JPEG/WebP) to the active live meeting (`entry_id < 0`)
/// or to a saved meeting (`entry_id >= 0`). Pass `timestamp_secs < 0.0` to use the current
/// meeting audio clock.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_attach_image(
    handle: *mut TdHandle,
    entry_id: i64,
    source_path: *const c_char,
    title: *const c_char,
    comment: *const c_char,
    timestamp_secs: f32,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = (|| {
        let src = unsafe { cstr_to_string(source_path) }?;
        let t = if title.is_null() {
            None
        } else {
            unsafe { cstr_to_string(title) }
                .ok()
                .filter(|s| !s.trim().is_empty())
        };
        let c = if comment.is_null() {
            None
        } else {
            unsafe { cstr_to_string(comment) }
                .ok()
                .filter(|s| !s.trim().is_empty())
        };
        let eid = if entry_id < 0 {
            None
        } else {
            Some(entry_id as u64)
        };
        let ts = if timestamp_secs >= 0.0 && timestamp_secs.is_finite() {
            Some(timestamp_secs)
        } else {
            None
        };
        h.engine.attach_image(eid, src, t, c, ts)
    })();
    to_c_json(res)
}

/// Removes an archived attachment from the active meeting (`entry_id < 0`) or a saved meeting.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_remove_attachment(
    handle: *mut TdHandle,
    entry_id: i64,
    attachment_id: *const c_char,
) -> *mut c_char {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return to_c_json::<()>(Err("null handle".to_string()));
    };
    let res = (|| {
        let att_id = unsafe { cstr_to_string(attachment_id) }?;
        let eid = if entry_id < 0 {
            None
        } else {
            Some(entry_id as u64)
        };
        h.engine.remove_attachment(eid, att_id).map(|()| true)
    })();
    to_c_json(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn take_json(ptr: *mut c_char) -> serde_json::Value {
        assert!(!ptr.is_null());
        let s = unsafe { CStr::from_ptr(ptr).to_str().unwrap().to_string() };
        unsafe { td_free_string(ptr) };
        serde_json::from_str(&s).expect("valid json")
    }

    #[test]
    fn c_abi_smoke_and_four_byte_utf8_emoji_roundtrip() {
        let models_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        if !models_dir.join("silero_vad.onnx").exists() {
            return;
        }
        let tmp = std::env::temp_dir().join(format!(
            "td-android-ffi-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let c_data = CString::new(tmp.to_string_lossy().as_ref()).unwrap();
        let c_models = CString::new(models_dir.to_string_lossy().as_ref()).unwrap();

        let h = unsafe { td_engine_new(c_data.as_ptr(), c_models.as_ptr()) };
        assert!(!h.is_null());

        let reload = take_json(unsafe { td_reload_models(h) });
        assert_eq!(reload["ok"], true);

        let snap = take_json(unsafe { td_get_snapshot(h) });
        assert_eq!(snap["ok"]["models_ready"], true);
        assert!(snap["ok"]["catalog"].as_array().unwrap().len() >= 30);

        let live = take_json(unsafe { td_get_live_state(h) });
        assert_eq!(live["ok"]["state"], "idle");

        // 4-byte UTF-8 emojis in vocabulary & AI prompt round-trip cleanly.
        let vocab = CString::new(r#"["🚀 Launch","✨ Hyvä"]"#).unwrap();
        let v_res = take_json(unsafe { td_set_vocabulary(h, vocab.as_ptr()) });
        assert_eq!(v_res["ok"], true);

        let prompt = CString::new("Clean 🧹 ({lang}):\n{transcript}").unwrap();
        let p_res = take_json(unsafe { td_set_ai_prompt(h, prompt.as_ptr()) });
        assert_eq!(p_res["ok"], true);

        // Start meeting, add emoji bookmark, verify live state & cancel cleanly.
        let start = take_json(unsafe { td_start_meeting(h, std::ptr::null()) });
        assert_eq!(start["ok"], true);
        let note = CString::new("🎯 Decision 🚀").unwrap();
        let bm = take_json(unsafe { td_add_bookmark(h, note.as_ptr()) });
        assert!(bm["ok"].as_str().unwrap().contains("🎯 Decision 🚀"));
        let live_during = take_json(unsafe { td_get_live_state(h) });
        assert!(
            live_during["ok"]["committed_text"]
                .as_str()
                .unwrap()
                .contains("🎯 Decision 🚀")
        );
        let cancel = take_json(unsafe { td_cancel_meeting(h) });
        assert_eq!(cancel["ok"], true);

        let snap2 = take_json(unsafe { td_get_snapshot(h) });
        assert_eq!(snap2["ok"]["context_phrases"][0], "🚀 Launch");
        assert!(
            snap2["ok"]["ai_prompt_template"]
                .as_str()
                .unwrap()
                .contains("🧹")
        );

        // Validate Rust-backed voices.json import round-trip (embeddings + 4-byte emoji name).
        let mut vec256 = vec![0.0f32; 256];
        vec256[0] = 1.0;
        let voices_payload = serde_json::json!([{
            "name": "🎤 Alice",
            "embeddings": [vec256],
            "samples_count": 2
        }])
        .to_string();
        let c_voices = CString::new(voices_payload).unwrap();
        let imp = take_json(unsafe { td_import_voices_json(h, c_voices.as_ptr()) });
        assert_eq!(imp["ok"][0]["name"], "🎤 Alice");
        let bad = CString::new("[]").unwrap();
        let bad_imp = take_json(unsafe { td_import_voices_json(h, bad.as_ptr()) });
        assert!(bad_imp["error"].is_string());

        unsafe { td_engine_free(h) };
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
