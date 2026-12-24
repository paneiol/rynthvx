#pragma once

#include <limits>
#include <span>
#include <vector>

#include "openv7/types.hpp"

namespace openv7::vsm_pitch {

inline constexpr float Gap = -std::numeric_limits<float>::max();

std::vector<float> resample(std::span<const float> x, float ratio);

struct KeyPoint {
    int x;
    float v;
};

std::vector<float> constrained_spline(std::span<const KeyPoint> points);

std::vector<float> note_pitch(std::span<const float> pitch, std::span<const float> residual, int midi, const AiNoteExpression& expression);

void add_vibrato(std::span<float> pitch, std::span<const float> residual, const NoteVibrato& vibrato, float model_gain,
                 const AiNoteExpression& expression);

struct PitchNote {
    int lo;
    int hi;
    int midi;
    float pitch_offset;
    AiNoteExpression expression;
    NoteVibrato vibrato;
};

std::vector<PitchNote> pitch_notes(std::span<const Note> notes, std::span<const Phoneme> timed);

struct DirectPitchCurve {
    int first;
    std::vector<float> cents;
};

DirectPitchCurve direct_pitch(const PitchEdit& edit);

std::vector<float> f0_curve(std::span<const float> pitch, std::span<const float> residual, std::span<const PitchNote> notes,
                            int frames, float vibrato_gain, const PitchEdit* edit);

}
