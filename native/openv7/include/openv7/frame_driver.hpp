#pragma once

#include <span>
#include <vector>

#include "openv7/types.hpp"

namespace openv7::frame_driver {

float dynamics_gain(int dynamics, float offset_db = 0);

float bipolar(int value, int min, int max);

struct AmplitudeSpan {
    int first;
    int last;
    float whole;
    float start;
    float end;
};

std::vector<AmplitudeSpan> amplitude_spans(std::span<const Note> notes, std::span<const Phoneme> timed);

std::vector<float> expression_ramps(std::span<const AmplitudeSpan> spans, int frames);

float control(int expression, int k, float ramp = 0);

std::vector<float> gate(std::span<const Phoneme> timed, int frames, bool breaths);

}
