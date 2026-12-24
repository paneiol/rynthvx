#include "openv7/frame_driver.hpp"

#include <algorithm>
#include <cmath>

#include "openv7/util.hpp"

namespace openv7::frame_driver {

namespace {

int frame_of(double seconds) { return static_cast<int>(round_away(seconds * 200)); }

}

float dynamics_gain(int dynamics, float offset_db) {
    float db = std::clamp(offset_db, -24.f, 24.f);
    if (dynamics < 64) db = (std::log10(static_cast<float>(dynamics) * 0.015625f) * 14.8f - 0.0778f + db) / 20.f;
    else if (dynamics == 64) db /= 20.f;
    else db = (static_cast<float>(dynamics - 64) / 63.f * 7.6542f + db) / 20.f;
    return std::pow(10.f, db);
}

float bipolar(int value, int min, int max) {
    int v = std::clamp(value, min, max);
    return v < 1 ? static_cast<float>(v) * 0.015625f : static_cast<float>(v) / 63.f;
}

std::vector<AmplitudeSpan> amplitude_spans(std::span<const Note> notes, std::span<const Phoneme> timed) {
    std::vector<AmplitudeSpan> spans;
    for (size_t i = 0; i < notes.size(); i++) {
        if (notes[i].rest()) continue;
        const Phoneme *first = nullptr, *last = nullptr;
        for (const auto& p : timed) {
            if (p.note != static_cast<int>(i)) continue;
            if (!first) first = &p;
            last = &p;
        }
        const auto& e = notes[i].expression;
        spans.push_back({frame_of(first->start), frame_of(last->end), e.amplitude_whole, e.amplitude_start, e.amplitude_end});
    }
    return spans;
}

std::vector<float> expression_ramps(std::span<const AmplitudeSpan> spans, int frames) {
    std::vector<float> ramps(frames, 0.f);
    for (const auto& span : spans) {
        int first = std::clamp(span.first, 0, frames - 1), end = std::clamp(span.last, 0, frames - 1);
        float whole = (span.whole - 0.5f) * 2.f, start = (span.start - 0.5f) * 2.f, finish = (span.end - 0.5f) * 2.f;
        int half = (end - first) / 2, mid = first + half;
        for (int f = first; f < end; f++) {
            float v = f < mid ? lerp(start, whole, static_cast<float>(f - mid + half) / static_cast<float>(half))
                              : lerp(whole, finish, static_cast<float>(f - mid) / static_cast<float>(end - mid));
            ramps[f] = std::clamp(v, -1.f, 1.f);
        }
    }
    return ramps;
}

float control(int expression, int k, float ramp) {
    float x = static_cast<float>(expression - 50) / 50.f;
    if (ramp != 0) x = std::clamp(ramp + x, -1.f, 1.f);
    float kk = static_cast<float>(k) / 3000.f;
    return std::clamp(x - kk * x * x + kk, -1.f, 1.f);
}

std::vector<float> gate(std::span<const Phoneme> timed, int frames, bool breaths) {
    auto silent = [&](const Phoneme& p) { return p.name == "sil" || (!breaths && p.name == "br"); };
    std::vector<float> gate(frames, 1.f);
    const int count = static_cast<int>(timed.size());
    for (int first = 0; first < count; first++) {
        if (!silent(timed[first])) continue;
        int last = first;
        while (last + 1 < count && silent(timed[last + 1])) last++;
        int s = frame_of(timed[first].start);
        int e = frame_of(timed[last].end);
        bool followed = last < count - 1 && !(breaths && timed[last + 1].name == "br");
        if (e - s > 13) {
            for (int f = std::max(s, 0); f < e && f < frames; f++) {
                if (f < s + 8) {
                    if (first == 0) gate[f] = 0;
                    else if (f > s + 2) gate[f] = 1.f - static_cast<float>(f - s - 2) / 6.f;
                } else if (!followed || f < e - 7) {
                    gate[f] = 0;
                } else if (f < e - 3) {
                    gate[f] = static_cast<float>(f - (e - 7)) * 0.25f;
                }
            }
        }
        first = last;
    }
    return gate;
}

}
