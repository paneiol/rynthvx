#pragma once

#include <memory>
#include <span>

namespace openv7 {

// The engine's stage behind the vocoder: a pitch-synchronous sinusoidal analysis that hands back the harmonic and the
// aperiodic part of each 320-sample block separately, 2048 samples late. It also shifts pitch where the requested f0
// lies outside the vocoder's range, warps formants and can add breath noise.
class HarmonicSplit {
public:
    static constexpr int Block = 320, Delay = 2048;

    HarmonicSplit();
    ~HarmonicSplit();

    struct Step {
        std::span<const float> wave, phase, hz, target_hz;
        float voiced, warp, breath;
    };

    void process(const Step& step, std::span<float> harmonic, std::span<float> aperiodic);

    struct State;

private:
    std::unique_ptr<State> s_;
};

}
