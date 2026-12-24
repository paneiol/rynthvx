#pragma once

#include <array>
#include <span>
#include <vector>

#include "openv7/types.hpp"
#include "openv7/vtmg_model.hpp"

namespace openv7::timing {

inline constexpr int Width = 26 + 4 * 14;

// A take picks the timing model's condition and how much of the learned vowel offset is kept.
struct Take {
    int condition;
    float snap;
};

// Indexed by the voice's native language (JA, EN, ZH) and the part's take number.
inline constexpr std::array<std::array<Take, 5>, 3> Takes = {{
    {{{10, 0.f}, {17, 1.f}, {15, 1.f}, {19, 0.f}, {8, 1.f}}},
    {{{3, 0.f}, {5, 1.f}, {2, 1.f}, {1, 0.f}, {0, 1.f}}},
    {{{24, 0.f}, {20, 1.f}, {8, 1.f}, {2, 0.f}, {1, 1.f}}},
}};

std::vector<float> rows(std::span<const Note> notes, int& rows);

std::vector<Phoneme> phonemes(std::span<const Note> notes, std::span<const float> outputs, const StringMap<float>& weights, float snap);

std::vector<Phoneme> run(const VtmgModel& model, std::span<const Note> notes, Take take);

std::vector<Phoneme> edit(std::span<const Phoneme> timed, std::span<const Note> notes, double tick);

struct Section {
    double origin;
    std::vector<Phoneme> phonemes;
};

std::vector<Section> sections(std::span<const Phoneme> timed);

}
