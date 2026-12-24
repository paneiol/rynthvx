#pragma once

#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "openv7/manifest.hpp"
#include "openv7/score.hpp"

namespace openv7 {

struct VoiceOptions {
    // Voice type name from the manifest; the first one when empty.
    std::string voice_type;
    // Timbre and pitch row to sing with instead of the voice type's.
    std::optional<int> speaker;
    // Language whose timing takes the voice uses: 0 Japanese, 1 English, 4 Chinese.
    int native_language = 0;
};

struct RenderResult {
    std::vector<float> samples;
    PitchTrack pitch;
};

class Voice {
public:
    static constexpr int SampleRate = 44100;

    Voice(const std::string& directory, const VoiceOptions& options = {});
    ~Voice();

    const Manifest& manifest() const;
    std::vector<std::string> speakers() const;

    RenderResult render(const Score& score) const;

    std::vector<std::vector<int>> phoneme_positions(const Score& score) const;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

}
