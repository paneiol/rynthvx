#include "openv7/manifest.hpp"

#include <charconv>
#include <cstdlib>
#include <filesystem>
#include <string>

#include "openv7/util.hpp"

namespace openv7 {

namespace {

constexpr std::string_view Format = "vocaloid/7/voice-bank-manifest.v1";

int integer(std::string_view key, std::string_view value) {
    int result = 0;
    auto [end, error] = std::from_chars(value.data(), value.data() + value.size(), result);
    if (error != std::errc() || end != value.data() + value.size()) throw InvalidDataError("Voice manifest: " + std::string(key) + " must be an integer.");
    return result;
}

float decimal(std::string_view key, std::string_view value) {
    // Floating-point from_chars is unavailable below iOS 16.3 / macOS 13.3.
    std::string copy(value);
    char* end = nullptr;
    float result = std::strtof(copy.c_str(), &end);
    if (copy.empty() || end != copy.c_str() + copy.size()) throw InvalidDataError("Voice manifest: " + std::string(key) + " must be a number.");
    return result;
}

}

Manifest Manifest::parse(std::string_view text) {
    Manifest manifest;
    VoiceType* type = nullptr;
    bool known = false;
    for (std::string_view raw : split(text, '\n', false)) {
        std::string_view line = trim(raw);
        if (line == "[[/VoiceBank]]") break;
        if (line == "[[VoiceType]]") type = &manifest.voice_types.emplace_back();
        else if (line == "[[/VoiceType]]") type = nullptr;
        size_t equals = line.find('=');
        if (line.starts_with('[') || equals == std::string_view::npos) continue;
        std::string_view key = line.substr(0, equals), value = line.substr(equals + 1);
        if (value.size() >= 2 && value.front() == '"' && value.back() == '"') value = value.substr(1, value.size() - 2);
        if (key == "Format") known = value == Format;
        else if (key == "BankName") manifest.bank_name = value;
        else if (key == "Version") manifest.version = value;
        else if (!type) continue;
        else if (key == "VoiceTypeName") type->name = value;
        else if (key == "NModelName") type->timbre_model = value;
        else if (key == "PModelName") type->pitch_model = value;
        else if (key == "TModelName") type->timing_model = value;
        else if (key == "NIdx") type->timbre_row = integer(key, value);
        else if (key == "PIdx") type->pitch_row = integer(key, value);
        else if (key == "ParamDyn") type->param_dyn = decimal(key, value);
        else if (key == "ParamExp") type->param_exp = integer(key, value);
        else if (key == "ParamAir") type->param_air = integer(key, value);
        else if (key == "ParamChar") type->param_char = integer(key, value);
        else if (key == "VibratoGain") type->vibrato_gain = decimal(key, value);
    }
    if (!known) throw InvalidDataError("Not a VOCALOID7 voice bank manifest.");
    if (manifest.voice_types.empty()) throw InvalidDataError("The voice manifest lists no voice types.");
    return manifest;
}

Manifest Manifest::load(const std::string& voice_directory) {
    namespace fs = std::filesystem;
    for (const auto& entry : fs::directory_iterator(voice_directory))
        if (entry.path().extension() == ".vmanifest") return parse(read_text(entry.path()));
    throw InvalidDataError("No .vmanifest in " + voice_directory + ".");
}

const VoiceType& Manifest::voice_type(std::string_view name) const {
    for (const auto& type : voice_types)
        if (type.name == name) return type;
    throw InvalidDataError("The voice has no voice type '" + std::string(name) + "'.");
}

}
