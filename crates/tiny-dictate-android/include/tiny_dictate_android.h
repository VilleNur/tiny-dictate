#ifndef TINY_DICTATE_ANDROID_H
#define TINY_DICTATE_ANDROID_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct TdHandle TdHandle;

void td_free_string(char* ptr);

TdHandle* td_engine_new(const char* data_dir, const char* models_dir);
void td_engine_free(TdHandle* handle);

char* td_get_snapshot(TdHandle* handle);
char* td_get_live_state(TdHandle* handle);
char* td_reload_models(TdHandle* handle);

char* td_start_meeting(TdHandle* handle, const char* lang_override);
void td_push_pcm_i16(TdHandle* handle, const int16_t* samples, size_t len);
char* td_add_bookmark(TdHandle* handle, const char* note);
char* td_stop_meeting(TdHandle* handle);
char* td_cancel_meeting(TdHandle* handle);

char* td_set_language_mode(TdHandle* handle, const char* mode);
char* td_set_active_languages(TdHandle* handle, const char* langs_json);
char* td_set_diarization(TdHandle* handle, bool enabled, float threshold);
char* td_set_vocabulary(TdHandle* handle, const char* phrases_json);
char* td_set_ai_prompt(TdHandle* handle, const char* template_str);

char* td_enroll_voice_i16(TdHandle* handle, const char* name, const int16_t* samples, size_t len);
char* td_enroll_voice_scoped_i16(TdHandle* handle, const char* name, const int16_t* samples, size_t len, bool temporary);
char* td_clear_temp_voices(TdHandle* handle);
char* td_import_voices_json(TdHandle* handle, const char* raw_json);
char* td_delete_voice(TdHandle* handle, const char* name);

char* td_rename_speaker(TdHandle* handle, uint64_t id, const char* from, const char* to, bool learn_voice);
char* td_build_ai_prompt(TdHandle* handle, uint64_t id);
char* td_delete_meeting(TdHandle* handle, uint64_t id, bool delete_file);
char* td_attach_image(
    TdHandle* handle,
    int64_t entry_id,
    const char* source_path,
    const char* title,
    const char* comment,
    float timestamp_secs);
char* td_remove_attachment(TdHandle* handle, int64_t entry_id, const char* attachment_id);

#ifdef __cplusplus
}
#endif

#endif // TINY_DICTATE_ANDROID_H
