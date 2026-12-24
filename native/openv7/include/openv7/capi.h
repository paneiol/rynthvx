#pragma once

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct OpenV7Voice OpenV7Voice;

typedef struct OpenV7Render {
    float* samples;
    size_t sample_count;
    float* pitches;
    size_t pitch_count;
    double pitch_frame_ms;
    char* phonemes_json;
    char* positions_json;
} OpenV7Render;

/* Frees a string returned by this library (error messages and list JSON). */
void openv7_free(void* pointer);

/* Returns a malloc'd JSON description of the voice bank manifest, or NULL with *error set. */
char* openv7_manifest_json(const char* directory, char** error);

/* Opens a voice bank. speaker < 0 selects the voice type's own row. */
OpenV7Voice* openv7_open(const char* directory, const char* voice_type, int speaker, int native_language, char** error);
void openv7_close(OpenV7Voice* voice);
char* openv7_speakers_json(OpenV7Voice* voice);

/* Renders a score JSON. Score ticks use the score's tempo; samples are 44.1 kHz mono. */
int openv7_render(OpenV7Voice* voice, const char* score_json, const char* native_directory, OpenV7Render* result, char** error);
void openv7_render_free(OpenV7Render* result);

#ifdef __cplusplus
}
#endif
