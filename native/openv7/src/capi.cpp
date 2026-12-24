#include "openv7/capi.h"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <new>
#include <string>
#include <string_view>
#include <vector>

#include "openv7/manifest.hpp"
#include "openv7/phonemizer.hpp"
#include "openv7/score.hpp"
#include "openv7/voice.hpp"

struct OpenV7Voice {
    openv7::Voice voice;
    OpenV7Voice(const std::string& directory, const openv7::VoiceOptions& options) : voice(directory, options) {}
};

namespace {

char* duplicate(std::string_view text) {
    char* result = static_cast<char*>(std::malloc(text.size() + 1));
    if (!result) return nullptr;
    std::memcpy(result, text.data(), text.size());
    result[text.size()] = '\0';
    return result;
}

void set_error(char** error, std::string_view message) {
    if (error) *error = duplicate(message);
}

std::string json_string(std::string_view text) {
    std::string out = "\"";
    for (unsigned char c : text) {
        switch (c) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (c < 0x20) {
                char buffer[8];
                std::snprintf(buffer, sizeof buffer, "\\u%04x", c);
                out += buffer;
            } else {
                out += static_cast<char>(c);
            }
        }
    }
    out += '"';
    return out;
}

std::string manifest_json(const openv7::Manifest& manifest) {
    std::string out = "{\"bankName\":" + json_string(manifest.bank_name) + ",\"version\":" + json_string(manifest.version) + ",\"voiceTypes\":[";
    for (size_t i = 0; i < manifest.voice_types.size(); i++) {
        if (i) out += ',';
        out += json_string(manifest.voice_types[i].name);
    }
    out += "]}";
    return out;
}

std::string speakers_json(const std::vector<std::string>& rows) {
    std::string out = "[";
    for (size_t i = 0; i < rows.size(); i++) {
        if (i) out += ',';
        out += json_string(rows[i]);
    }
    out += "]";
    return out;
}

} // namespace

extern "C" {

void openv7_free(void* pointer) { std::free(pointer); }

char* openv7_manifest_json(const char* directory, char** error) {
    if (error) *error = nullptr;
    if (!directory) {
        set_error(error, "Voice directory is missing.");
        return nullptr;
    }
    try {
        auto manifest = openv7::Manifest::load(directory);
        auto text = manifest_json(manifest);
        char* result = duplicate(text);
        if (!result) set_error(error, "Out of memory.");
        return result;
    } catch (const std::exception& e) {
        set_error(error, e.what());
        return nullptr;
    } catch (...) {
        set_error(error, "Unknown error while reading the voice manifest.");
        return nullptr;
    }
}

OpenV7Voice* openv7_open(const char* directory, const char* voice_type, int speaker, int native_language, char** error) {
    if (error) *error = nullptr;
    if (!directory) {
        set_error(error, "Voice directory is missing.");
        return nullptr;
    }
    try {
        openv7::VoiceOptions options;
        if (voice_type) options.voice_type = voice_type;
        if (speaker >= 0) options.speaker = speaker;
        options.native_language = native_language;
        return new OpenV7Voice(directory, options);
    } catch (const std::exception& e) {
        set_error(error, e.what());
        return nullptr;
    } catch (...) {
        set_error(error, "Unknown error while opening the voice.");
        return nullptr;
    }
}

void openv7_close(OpenV7Voice* voice) { delete voice; }

char* openv7_speakers_json(OpenV7Voice* voice) {
    if (!voice) return nullptr;
    try {
        auto text = speakers_json(voice->voice.speakers());
        return duplicate(text);
    } catch (...) {
        return nullptr;
    }
}

int openv7_render(OpenV7Voice* voice, const char* score_json, const char* native_directory, OpenV7Render* result, char** error) {
    if (error) *error = nullptr;
    if (result) std::memset(result, 0, sizeof *result);
    if (!voice || !score_json || !result) {
        set_error(error, "Voice, score and result are required.");
        return 0;
    }
    try {
        auto score = openv7::parse_score(std::string_view(score_json));
        std::stable_sort(score.notes.begin(), score.notes.end(), [](const auto& a, const auto& b) { return a.startTick < b.startTick; });
        openv7::validate_score(score, false);
        openv7::phonemizer::phonemize_score(score, native_directory ? native_directory : "");
        if (score.notes.empty()) {
            set_error(error, "The score has no singable notes.");
            return 0;
        }
        auto positions = voice->voice.phoneme_positions(score);
        auto rendered = voice->voice.render(score);

        result->samples = static_cast<float*>(std::malloc(rendered.samples.size() * sizeof(float)));
        result->pitches = static_cast<float*>(std::malloc(rendered.pitch.pitches.size() * sizeof(float)));
        if ((!result->samples && !rendered.samples.empty()) || (!result->pitches && !rendered.pitch.pitches.empty())) {
            openv7_render_free(result);
            set_error(error, "Out of memory.");
            return 0;
        }
        if (!rendered.samples.empty()) std::memcpy(result->samples, rendered.samples.data(), rendered.samples.size() * sizeof(float));
        if (!rendered.pitch.pitches.empty()) std::memcpy(result->pitches, rendered.pitch.pitches.data(), rendered.pitch.pitches.size() * sizeof(float));
        result->sample_count = rendered.samples.size();
        result->pitch_count = rendered.pitch.pitches.size();
        result->pitch_frame_ms = rendered.pitch.frameMs;

        std::string phonemes = "[";
        for (size_t i = 0; i < score.notes.size(); i++) {
            if (i) phonemes += ',';
            phonemes += "{\"startTick\":" + std::to_string(score.notes[i].startTick) + ",\"phonemes\":" + json_string(score.notes[i].phonemes) + "}";
        }
        phonemes += ']';
        std::string ticks = "[";
        for (size_t i = 0; i < positions.size(); i++) {
            if (i) ticks += ',';
            ticks += '[';
            for (size_t k = 0; k < positions[i].size(); k++) {
                if (k) ticks += ',';
                ticks += std::to_string(positions[i][k]);
            }
            ticks += ']';
        }
        ticks += ']';
        result->phonemes_json = duplicate(phonemes);
        result->positions_json = duplicate(ticks);
        if (!result->phonemes_json || !result->positions_json) {
            openv7_render_free(result);
            set_error(error, "Out of memory.");
            return 0;
        }
        return 1;
    } catch (const std::exception& e) {
        if (result) openv7_render_free(result);
        set_error(error, e.what());
        return 0;
    } catch (...) {
        if (result) openv7_render_free(result);
        set_error(error, "Unknown error while rendering the voice.");
        return 0;
    }
}

void openv7_render_free(OpenV7Render* result) {
    if (!result) return;
    std::free(result->samples);
    std::free(result->pitches);
    std::free(result->phonemes_json);
    std::free(result->positions_json);
    std::memset(result, 0, sizeof *result);
}

} // extern "C"
