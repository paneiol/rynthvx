#include "openv7/frame_synth.hpp"

#include <algorithm>
#include <cmath>

#include "openv7/harmonic_split.hpp"
#include "openv7/score_features.hpp"

namespace openv7 {

namespace {

constexpr int Hop = FrameSynth::Hop, Width = FrameSynth::VectorWidth, Step = Vocoder::Hop;
// Offset of score time zero in the stream that leaves the harmonic split: the acoustic lead, the vocoder's latency
// and the split's own delay.
constexpr int StreamOffset = AcousticModel::Lead / 2 * Step + Vocoder::Latency * Step - Hop + HarmonicSplit::Delay;
constexpr int SideDelay = Vocoder::Latency - 1;
constexpr float GateFade = 0.5f, GateMinimum = 0.25f;

constexpr std::string_view FrontendKey = "6dbe9f75292d82b3cc6c57bd65089b20", AdjustGainKey = "d8464f81c0857c731b5110360aa3d6ae";

const StringSet Unvoiced = {"sil", "br",  "junk", "ch",  "cl",  "f",   "h",   "hh",  "hy",   "k",     "ky",   "p",   "py",    "s",  "sh",
                            "t",   "th",  "ts",   "ty",  "k_h", "p_h", "s\\", "s`",  "t_h",  "ts\\",  "ts\\_h", "ts_h", "ts`", "ts`_h", "x"};

float smoothstep(float x) {
    x = std::clamp(x, 0.f, 1.f);
    return (3.f - 2.f * x) * x * x;
}

// Long silences are faded out and back in rather than left to the networks.
float silence_gate(float duration, float elapsed) {
    if (duration < GateMinimum || duration < 2 * GateFade || elapsed < 0) return 1.f;
    if (elapsed < GateFade) return 1.f - smoothstep(elapsed / GateFade);
    if (elapsed >= duration - GateFade) return smoothstep((elapsed - (duration - GateFade)) / GateFade);
    return 0.f;
}

}

FrameSynth::FrameSynth(json::Value timbre)
    : acoustic_(timbre), vocoder_(timbre), adjust_gain_db_(timbre.get_property(AdjustGainKey).get_single()) {
    for (const auto& [name, id] : score_features::table(timbre.get_property(FrontendKey))) {
        if (static_cast<size_t>(id) >= unvoiced_.size()) unvoiced_.resize(id + 1);
        unvoiced_[id] = Unvoiced.contains(name);
    }
}

FrameSynth::Channels FrameSynth::run(const Frames& in, int speaker) const {
    const int frames = static_cast<int>(in.cents.size());
    const int samples = frames * Hop, steps = (samples + StreamOffset + Step - 1) / Step, extended = std::max(2 * steps - AcousticModel::Lead, frames);
    auto source = [&](int t) { return std::min(t, frames - 1); };

    std::vector<float> content(static_cast<size_t>(extended) * AcousticModel::Content), cents(extended), control(extended);
    std::vector<int> phonemes(extended);
    for (int t = 0; t < extended; t++) {
        const float* row = in.vectors.data() + static_cast<size_t>(source(t)) * Width;
        std::copy_n(row + 7, AcousticModel::Content, content.begin() + static_cast<size_t>(t) * AcousticModel::Content);
        phonemes[t] = static_cast<int>(std::lround(row[0]));
        cents[t] = in.cents[source(t)];
        control[t] = in.control[source(t)];
    }
    auto acoustic = acoustic_.run(content, cents, phonemes, control, speaker, in.lead_cents);

    // The vocoder takes every other frame, starting with the lead the acoustic model produced.
    auto frame_of = [&](int step) { return std::max(2 * step - AcousticModel::Lead, 0); };
    std::vector<float> condition(static_cast<size_t>(steps) * Vocoder::Condition), hz(steps), voiced(steps);
    for (int s = 0; s < steps; s++) {
        std::copy_n(acoustic.condition.begin() + static_cast<size_t>(2 * s) * Vocoder::Condition, Vocoder::Condition,
                    condition.begin() + static_cast<size_t>(s) * Vocoder::Condition);
        hz[s] = acoustic.hz[2 * s];
        int id = phonemes[frame_of(s)];
        voiced[s] = id >= 0 && static_cast<size_t>(id) < unvoiced_.size() && unvoiced_[id] ? 0.f : 1.f;
    }
    auto vocoded = vocoder_.synthesize(condition, hz, voiced);

    HarmonicSplit split;
    std::vector<float> stream0(static_cast<size_t>(steps) * Step), stream1(stream0.size());
    std::vector<float> zeros(Step), ramp(Step), target_ramp(Step);
    for (int s = 0; s < steps; s++) {
        int d = s - SideDelay;
        HarmonicSplit::Step step{{vocoded.samples.data() + static_cast<size_t>(s) * Step, Step}, zeros, zeros, zeros, 0.f, 0.f, 0.f};
        if (d >= 0) {
            float previous = d > 0 ? hz[d - 1] : 0.f, previous_target = d > 0 ? acoustic.hz_unclamped[2 * (d - 1)] : 0.f;
            float current = hz[d], current_target = acoustic.hz_unclamped[2 * d];
            for (int i = 0; i < Step; i++) {
                ramp[i] = previous + static_cast<float>(i) * (current - previous) / Step;
                target_ramp[i] = previous_target + static_cast<float>(i) * (current_target - previous_target) / Step;
            }
            int f = source(frame_of(d));
            step = {step.wave, {vocoded.phase.data() + static_cast<size_t>(d) * Step, Step}, ramp, target_ramp, voiced[d], in.warp[f], in.breath[f]};
        }
        split.process(step, {stream0.data() + static_cast<size_t>(s) * Step, Step}, {stream1.data() + static_cast<size_t>(s) * Step, Step});
    }

    Channels out{std::vector<float>(samples), std::vector<float>(samples)};
    float fixed = std::pow(10.f, (adjust_gain_db_ - acoustic_.loudness_db(speaker)) / 20.f);
    float g = 2.f * std::tan(628.31854f / SampleRate), g2 = g * g, norm = 4.f * g + g2 + 4.f;
    float b0 = g2 / norm, b1 = 2.f * g2 / norm, a1 = -(2.f * g2 - 8.f) / norm, a2 = -(g2 - 4.f * g + 4.f) / norm;
    auto level = [&](int frame) { return std::pow(10.f, acoustic.level_db[frame + AcousticModel::Lead] / 20.f); };
    float x1 = level(0), x2 = x1, y1 = x1, y2 = x1;
    for (int i = 0; i < samples; i++) {
        float x = level(i / Hop), y = b0 * x + b1 * x1 + b0 * x2 + a1 * y1 + a2 * y2;
        x2 = x1;
        x1 = x;
        y2 = y1;
        y1 = y;
        int frame = std::min((i + 128) / Hop, frames - 1);
        const float* row = in.vectors.data() + static_cast<size_t>(frame) * Width;
        float gain = y * fixed;
        if (std::lround(row[0]) == 0) gain *= silence_gate(row[5], static_cast<float>(i - frame * Hop) / SampleRate + row[6]);
        out.harmonic[i] = stream0[i + StreamOffset] * gain;
        out.aperiodic[i] = stream1[i + StreamOffset] * gain;
    }
    return out;
}

}
