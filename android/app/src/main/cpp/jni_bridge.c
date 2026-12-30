#include <jni.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include "tiny_dictate_android.h"

/*
 * Standard UTF-8 JNI bridge.
 * All strings cross JNI as `jbyteArray` (real RFC 3629 UTF-8) instead of JNI's
 * Modified UTF-8 (`GetStringUTFChars` / `NewStringUTF`), so 4-byte Unicode
 * characters (emoji in bookmarks, speaker names, vocabulary, prompts) never
 * corrupt or abort under Android CheckJNI.
 */

static jbyteArray bytes_from_cstr(JNIEnv* env, const char* s) {
    if (!s) {
        s = "{\"error\":\"null native response\"}";
    }
    size_t len = strlen(s);
    if (len > (size_t)INT32_MAX) {
        s = "{\"error\":\"native response too large\"}";
        len = strlen(s);
    }
    jbyteArray arr = (*env)->NewByteArray(env, (jsize)len);
    if (!arr || (*env)->ExceptionCheck(env)) {
        return NULL;
    }
    if (len > 0) {
        (*env)->SetByteArrayRegion(env, arr, 0, (jsize)len, (const jbyte*)s);
        if ((*env)->ExceptionCheck(env)) {
            return NULL;
        }
    }
    return arr;
}

static jbyteArray take_rust_bytes(JNIEnv* env, char* ptr) {
    jbyteArray out = bytes_from_cstr(env, ptr);
    if (ptr) {
        td_free_string(ptr);
    }
    return out;
}

/* Copies a UTF-8 jbyteArray into a newly allocated NUL-terminated C string. Returns NULL on NULL input or OOM. */
static char* copy_jbytes_utf8(JNIEnv* env, jbyteArray arr) {
    if (!arr) {
        return NULL;
    }
    jsize len = (*env)->GetArrayLength(env, arr);
    if (len < 0 || (*env)->ExceptionCheck(env)) {
        return NULL;
    }
    char* buf = (char*)malloc((size_t)len + 1);
    if (!buf) {
        return NULL;
    }
    if (len > 0) {
        (*env)->GetByteArrayRegion(env, arr, 0, len, (jbyte*)buf);
        if ((*env)->ExceptionCheck(env)) {
            free(buf);
            return NULL;
        }
    }
    buf[len] = '\0';
    return buf;
}

JNIEXPORT jlong JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeNew(
        JNIEnv* env, jobject thiz, jbyteArray dataDir, jbyteArray modelsDir) {
    (void)thiz;
    char* c_data = copy_jbytes_utf8(env, dataDir);
    char* c_models = copy_jbytes_utf8(env, modelsDir);
    if (!c_data || !c_models) {
        free(c_data);
        free(c_models);
        return 0;
    }
    TdHandle* handle = td_engine_new(c_data, c_models);
    free(c_data);
    free(c_models);
    return (jlong)(intptr_t)handle;
}

JNIEXPORT void JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeFree(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)env;
    (void)thiz;
    td_engine_free((TdHandle*)(intptr_t)handle);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeGetSnapshot(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)thiz;
    return take_rust_bytes(env, td_get_snapshot((TdHandle*)(intptr_t)handle));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeGetLiveState(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)thiz;
    return take_rust_bytes(env, td_get_live_state((TdHandle*)(intptr_t)handle));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeReloadModels(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)thiz;
    return take_rust_bytes(env, td_reload_models((TdHandle*)(intptr_t)handle));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeStartMeeting(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray langOverride) {
    (void)thiz;
    char* c_lang = copy_jbytes_utf8(env, langOverride);
    char* res = td_start_meeting((TdHandle*)(intptr_t)handle, c_lang);
    free(c_lang);
    return take_rust_bytes(env, res);
}

JNIEXPORT void JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativePushPcm(
        JNIEnv* env, jobject thiz, jlong handle, jshortArray pcm, jint length) {
    (void)thiz;
    if (!pcm || length <= 0) return;
    jsize arr_len = (*env)->GetArrayLength(env, pcm);
    if (arr_len <= 0 || (*env)->ExceptionCheck(env)) return;
    jsize clamped = length < arr_len ? length : arr_len;
    jshort* buf = (*env)->GetShortArrayElements(env, pcm, NULL);
    if (buf) {
        td_push_pcm_i16((TdHandle*)(intptr_t)handle, (const int16_t*)buf, (size_t)clamped);
        (*env)->ReleaseShortArrayElements(env, pcm, buf, JNI_ABORT);
    }
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeAddBookmark(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray note) {
    (void)thiz;
    char* c_note = copy_jbytes_utf8(env, note);
    char* res = td_add_bookmark((TdHandle*)(intptr_t)handle, c_note);
    free(c_note);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeStopMeeting(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)thiz;
    return take_rust_bytes(env, td_stop_meeting((TdHandle*)(intptr_t)handle));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeCancelMeeting(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)thiz;
    return take_rust_bytes(env, td_cancel_meeting((TdHandle*)(intptr_t)handle));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeSetLanguageMode(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray mode) {
    (void)thiz;
    char* c_mode = copy_jbytes_utf8(env, mode);
    if (!c_mode) return bytes_from_cstr(env, "{\"error\":\"invalid mode utf8\"}");
    char* res = td_set_language_mode((TdHandle*)(intptr_t)handle, c_mode);
    free(c_mode);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeSetActiveLanguages(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray langsJson) {
    (void)thiz;
    char* c_json = copy_jbytes_utf8(env, langsJson);
    if (!c_json) return bytes_from_cstr(env, "{\"error\":\"invalid langs utf8\"}");
    char* res = td_set_active_languages((TdHandle*)(intptr_t)handle, c_json);
    free(c_json);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeSetDiarization(
        JNIEnv* env, jobject thiz, jlong handle, jboolean enabled, jfloat threshold) {
    (void)thiz;
    return take_rust_bytes(env, td_set_diarization(
            (TdHandle*)(intptr_t)handle, enabled != JNI_FALSE, threshold));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeSetVocabulary(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray phrasesJson) {
    (void)thiz;
    char* c_json = copy_jbytes_utf8(env, phrasesJson);
    if (!c_json) return bytes_from_cstr(env, "{\"error\":\"invalid vocab utf8\"}");
    char* res = td_set_vocabulary((TdHandle*)(intptr_t)handle, c_json);
    free(c_json);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeSetAiPrompt(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray templateStr) {
    (void)thiz;
    char* c_tpl = copy_jbytes_utf8(env, templateStr);
    if (!c_tpl) return bytes_from_cstr(env, "{\"error\":\"invalid prompt utf8\"}");
    char* res = td_set_ai_prompt((TdHandle*)(intptr_t)handle, c_tpl);
    free(c_tpl);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeEnrollVoiceScoped(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray name, jshortArray pcm, jint length, jboolean temporary) {
    (void)thiz;
    char* c_name = copy_jbytes_utf8(env, name);
    if (!c_name) return bytes_from_cstr(env, "{\"error\":\"invalid voice name utf8\"}");
    if (!pcm || length <= 0) {
        free(c_name);
        return bytes_from_cstr(env, "{\"error\":\"empty audio buffer\"}");
    }
    jsize arr_len = (*env)->GetArrayLength(env, pcm);
    if (arr_len <= 0 || (*env)->ExceptionCheck(env)) {
        free(c_name);
        return bytes_from_cstr(env, "{\"error\":\"invalid audio array\"}");
    }
    jsize clamped = length < arr_len ? length : arr_len;
    jshort* buf = (*env)->GetShortArrayElements(env, pcm, NULL);
    if (!buf) {
        free(c_name);
        return bytes_from_cstr(env, "{\"error\":\"failed pinning audio array\"}");
    }
    char* res = td_enroll_voice_scoped_i16(
            (TdHandle*)(intptr_t)handle,
            c_name,
            (const int16_t*)buf,
            (size_t)clamped,
            temporary != JNI_FALSE);
    (*env)->ReleaseShortArrayElements(env, pcm, buf, JNI_ABORT);
    free(c_name);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeClearTempVoices(
        JNIEnv* env, jobject thiz, jlong handle) {
    (void)thiz;
    return take_rust_bytes(env, td_clear_temp_voices((TdHandle*)(intptr_t)handle));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeImportVoicesJson(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray rawJson) {
    (void)thiz;
    char* c_json = copy_jbytes_utf8(env, rawJson);
    if (!c_json) return bytes_from_cstr(env, "{\"error\":\"invalid voices.json utf8\"}");
    char* res = td_import_voices_json((TdHandle*)(intptr_t)handle, c_json);
    free(c_json);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeDeleteVoice(
        JNIEnv* env, jobject thiz, jlong handle, jbyteArray name) {
    (void)thiz;
    char* c_name = copy_jbytes_utf8(env, name);
    if (!c_name) return bytes_from_cstr(env, "{\"error\":\"invalid voice name utf8\"}");
    char* res = td_delete_voice((TdHandle*)(intptr_t)handle, c_name);
    free(c_name);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeRenameSpeaker(
        JNIEnv* env, jobject thiz, jlong handle, jlong id, jbyteArray from, jbyteArray to, jboolean learnVoice) {
    (void)thiz;
    char* c_from = copy_jbytes_utf8(env, from);
    char* c_to = copy_jbytes_utf8(env, to);
    if (!c_from || !c_to) {
        free(c_from);
        free(c_to);
        return bytes_from_cstr(env, "{\"error\":\"invalid speaker name utf8\"}");
    }
    char* res = td_rename_speaker(
            (TdHandle*)(intptr_t)handle, (uint64_t)id, c_from, c_to, learnVoice != JNI_FALSE);
    free(c_from);
    free(c_to);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeBuildAiPrompt(
        JNIEnv* env, jobject thiz, jlong handle, jlong id) {
    (void)thiz;
    return take_rust_bytes(env, td_build_ai_prompt((TdHandle*)(intptr_t)handle, (uint64_t)id));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeDeleteMeeting(
        JNIEnv* env, jobject thiz, jlong handle, jlong id, jboolean deleteFile) {
    (void)thiz;
    return take_rust_bytes(env, td_delete_meeting(
            (TdHandle*)(intptr_t)handle, (uint64_t)id, deleteFile != JNI_FALSE));
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeAttachImage(
        JNIEnv* env,
        jobject thiz,
        jlong handle,
        jlong entryId,
        jbyteArray sourcePath,
        jbyteArray title,
        jbyteArray comment,
        jfloat timestampSecs) {
    (void)thiz;
    char* c_src = copy_jbytes_utf8(env, sourcePath);
    if (!c_src) return bytes_from_cstr(env, "{\"error\":\"invalid source path utf8\"}");
    char* c_title = copy_jbytes_utf8(env, title);
    char* c_comment = copy_jbytes_utf8(env, comment);
    char* res = td_attach_image(
            (TdHandle*)(intptr_t)handle,
            (int64_t)entryId,
            c_src,
            c_title,
            c_comment,
            (float)timestampSecs);
    free(c_src);
    free(c_title);
    free(c_comment);
    return take_rust_bytes(env, res);
}

JNIEXPORT jbyteArray JNICALL
Java_com_tinydictate_meeting_NativeEngine_nativeRemoveAttachment(
        JNIEnv* env,
        jobject thiz,
        jlong handle,
        jlong entryId,
        jbyteArray attachmentId) {
    (void)thiz;
    char* c_id = copy_jbytes_utf8(env, attachmentId);
    if (!c_id) return bytes_from_cstr(env, "{\"error\":\"invalid attachment id utf8\"}");
    char* res = td_remove_attachment((TdHandle*)(intptr_t)handle, (int64_t)entryId, c_id);
    free(c_id);
    return take_rust_bytes(env, res);
}
