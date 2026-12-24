#pragma once

#include <memory>
#include <span>
#include <vector>

#include "openv7/json.hpp"

namespace openv7 {

class AcousticModel {
public:
    static constexpr int Content = 32, Latent = 192, Conditions = 9, Embedding = 16, Width = Latent + Conditions + Embedding;

    explicit AcousticModel(json::Value timbre);
    ~AcousticModel();

    // The engine also synthesises this many frames ahead of the first one it is given.
    static constexpr int Lead = 32;

    int speakers() const;
    float loudness_db(int speaker) const;

    // Rows start `Lead` frames before the input.
    struct Frames {
        std::vector<float> condition;
        std::vector<float> hz, hz_unclamped;
        std::vector<float> level_db;
    };

    // One row per 5 ms frame: 32 content features, pitch in cents from A4, phoneme id and control in [-1, 1].
    // The lead frames repeat the first frame with neutral control and their own pitch.
    Frames run(std::span<const float> content, std::span<const float> cents, std::span<const int> phonemes, std::span<const float> control,
               int speaker, float lead_cents) const;

    struct Weights;

private:
    std::unique_ptr<Weights> w_;
};

}
