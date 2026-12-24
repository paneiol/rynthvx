#pragma once

#include <string>
#include <string_view>
#include <vector>

namespace openv7 {

struct VoiceType {
    std::string name;
    std::string timbre_model, pitch_model, timing_model;
    int timbre_row = 0, pitch_row = 0;
    // Dynamics offset in dB, expression curve (50 neutral), and the centres the air and character controls are bent around.
    float param_dyn = 0;
    int param_exp = 50, param_air = 0, param_char = 0;
    float vibrato_gain = 1;
};

struct Manifest {
    std::string bank_name, version;
    std::vector<VoiceType> voice_types;

    static Manifest parse(std::string_view text);
    static Manifest load(const std::string& voice_directory);

    const VoiceType& voice_type(std::string_view name) const;
};

}
