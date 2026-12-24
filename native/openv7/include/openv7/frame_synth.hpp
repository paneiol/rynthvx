#pragma once

#include <span>
#include <vector>

#include "openv7/acoustic_model.hpp"
#include "openv7/json.hpp"
#include "openv7/vocoder.hpp"

namespace openv7 {

class FrameSynth {
public:
    static constexpr int SampleRate = 32000, Hop = 160, VectorWidth = 47;

    explicit FrameSynth(json::Value timbre);

    int speakers() const { return acoustic_.speakers(); }

    // One row per 5 ms frame. `vectors` holds 7 record values and 40 frontend features per frame.
    struct Frames {
        std::span<const float> vectors;
        std::span<const float> cents;
        std::span<const float> control;
        std::span<const float> warp;
        std::span<const float> breath;
        // Pitch the engine was started with, which it holds until the first frame arrives.
        float lead_cents;
    };

    struct Channels {
        std::vector<float> harmonic, aperiodic;
    };

    Channels run(const Frames& frames, int speaker) const;

private:
    AcousticModel acoustic_;
    Vocoder vocoder_;
    std::vector<bool> unvoiced_;
    float adjust_gain_db_;
};

}
