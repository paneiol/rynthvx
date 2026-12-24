#pragma once

#include <cstdint>
#include <optional>
#include <string>
#include <span>
#include <string_view>
#include <utility>
#include <vector>

#include "openv7/json.hpp"
#include "openv7/types.hpp"

namespace openv7 {

struct ScoreVibrato {
    int depth = 64;
    int rate = 64;
    std::optional<int> beginRate;
    bool ai = true;
};

struct ScoreNote {
    int64_t startTick;
    int64_t durationTick;
    int pitch;
    std::string lyric;
    std::string phonemes;
    std::optional<int> languageId;
    std::optional<std::vector<std::optional<int>>> phonemeTicks;
    std::optional<std::string> phoneticHint;
    AiNoteExpression aiParams;
    std::optional<ScoreVibrato> vibrato;
};

std::span<const std::pair<std::string_view, float AiNoteExpression::*>> ai_param_names();

struct ControllerEvent {
    int64_t tick;
    int value;
};

struct Controller {
    std::string name;
    std::vector<ControllerEvent> events;
};

struct Breath {
    int64_t startTick;
    int64_t durationTick;
};

struct Score {
    double tempoBpm;
    int languageId;
    int take = 0;
    std::vector<ScoreNote> notes;
    std::optional<std::vector<float>> pitch;
    std::optional<std::vector<int64_t>> pitchTicks;
    std::optional<std::vector<Controller>> controllers;
    std::optional<std::vector<Breath>> breaths;
};

struct PitchTrack {
    double frameMs;
    std::vector<float> pitches;
};

Score parse_score(json::Value root);
Score parse_score(std::string_view json_text);

void validate_score(const Score& score, bool phonemized = true);

struct ScoreNotes {
    std::vector<Note> notes;
    std::vector<int> index;
    std::vector<std::vector<int>> sources;
};

ScoreNotes build_notes(const Score& score, double tick);

}
