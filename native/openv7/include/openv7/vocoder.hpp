#pragma once

#include <memory>
#include <span>
#include <vector>

#include "openv7/json.hpp"

namespace openv7 {

class Vocoder {
public:
    static constexpr int SampleRate = 32000, Hop = 320, Condition = 217, Lookahead = 24;

    explicit Vocoder(json::Value timbre);
    ~Vocoder();

    struct Output {
        std::vector<float> samples;
        std::vector<float> phase;
    };

    // One condition row, f0 and voicing flag per 10 ms call. `phase` is the fundamental's phase per input sample, counted
    // from zero; the audio for a call's input comes out `Latency` calls later and the calls before that are silent.
    static constexpr int Latency = 31;
    Output synthesize(std::span<const float> condition, std::span<const float> hz, std::span<const float> voiced) const;

    struct Weights;

private:
    std::unique_ptr<Weights> w_;
};

}
