#include "openv7/timing.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

#include "openv7/score_features.hpp"

namespace openv7::timing {

namespace {

constexpr int None = 14;

struct Record {
    double start, end;
    int midi;
    bool rest;
    const std::vector<std::string>* phonemes;
    int meter;
    float position;
    bool flag;
};

const std::vector<std::string> PadPhonemes = {"sil"};
const Record Pad = {0, 2, -1, true, &PadPhonemes, 0, 0, false};

int timing_class(const std::string& name) {
    if (name == "junk") return 13;
    int c = score_features::phoneme_class(name);
    return c == 13 ? None : c;
}

int nucleus_index(const std::vector<std::string>& phonemes) {
    for (int i = static_cast<int>(phonemes.size()) - 1; i >= 0; i--) {
        if (score_features::nuclei().contains(phonemes[i])) return i;
    }
    return 0;
}

Record to_record(const Note& note) {
    return {note.start, note.end, note.rest() ? -1 : static_cast<int>(round_even(*note.pitch * 0.01f)) + 69,
            note.rest() || (note.phonemes.size() == 1 && note.phonemes[0] == "sil"), &note.phonemes, note.meter, note.position, note.flag};
}

void pair(float x, float lo, float hi, float* output) {
    float t = std::clamp((x - lo) / (hi - lo), 0.f, 1.f);
    output[0] = 1.f - t;
    output[1] = t;
}

void row(const Record& cur, const Record& prev, const Record& next, float* output) {
    const auto& ph = *cur.phonemes;
    int n = static_cast<int>(ph.size()), onset = nucleus_index(ph), coda = n - onset - 1;
    output[onset] = 1;
    output[n - onset + 2] = 1;
    output[6 + (onset > 0 ? timing_class(ph[0]) : None)] = 1;
    output[21 + (onset > 0 ? timing_class(ph[onset - 1]) : None)] = 1;
    output[36 + (coda > 0 ? timing_class(ph[n - coda]) : None)] = 1;
    output[51 + (coda > 0 ? timing_class(ph[n - 1]) : None)] = 1;
    output[66] = cur.flag ? 1 : 0;
    output[67] = prev.flag ? 1 : 0;
    output[68] = next.flag ? 1 : 0;
    output[69] = cur.rest ? 1 : 0;
    output[70] = prev.rest ? 1 : 0;
    output[71] = next.rest ? 1 : 0;
    pair(static_cast<float>(cur.rest || prev.rest ? 0 : cur.midi - prev.midi), -12.f, 12.f, output + 72);
    pair(static_cast<float>(cur.rest || next.rest ? 0 : next.midi - cur.midi), -12.f, 12.f, output + 74);
    pair(std::log(static_cast<float>(cur.end - cur.start)), std::log(0.05f), std::log(2.f), output + 76);
    float beat = cur.meter != 0 ? 1.f / static_cast<float>(cur.meter) : std::numeric_limits<float>::infinity();
    double pos = cur.position;
    output[78] = std::abs(pos) < 0.0010000000474974513 ? 1 : 0;
    output[79] = std::abs(std::fmod(pos, static_cast<double>(beat))) < 0.0010000000474974513 ? 1 : 0;
    output[80] = std::abs(std::fmod(pos, static_cast<double>(beat * 0.5f))) < 0.0010000000474974513 ? 1 : 0;
    output[81] = std::abs(std::fmod(pos, static_cast<double>(beat * 0.25f))) < 0.0010000000474974513 ? 1 : 0;
}

struct Entry {
    double start;
    std::vector<std::string> names;
    int cls;
    bool note_start;
    bool nucleus;
    float pitch;
    int note;
};

struct Split {
    double start;
    std::string name;
    int cls;
    bool note_start;
    bool nucleus;
    float pitch;
    int note;
};

double t0(float x) { return (x + 1.0) * 0.5 * 0.32 - 0.16; }
double t1(float x) { return (x + 1.0) * 0.5 * 0.31 + 0.01; }
float note_pitch(const Note& n) { return n.rest() ? -10000.f : round_even(*n.pitch * 0.01f) * 100.f; }

}

std::vector<float> rows(std::span<const Note> notes, int& rows) {
    std::vector<Record> recs(3, Pad);
    for (const auto& note : notes) recs.push_back(to_record(note));
    recs.insert(recs.end(), 3, Pad);
    rows = static_cast<int>(recs.size());
    std::vector<float> output(static_cast<size_t>(rows) * Width);
    for (int i = 0; i < rows; i++) {
        row(recs[i], i > 0 ? recs[i - 1] : Pad, i + 1 < rows ? recs[i + 1] : Pad, output.data() + static_cast<size_t>(i) * Width);
    }
    return output;
}

namespace {

// A lone onset consonant is held to the length range the engine allows for it.
const StringMap<std::pair<float, float>> OnsetRange = {
    {"b", {0.035f, 0.09989f}}, {"by", {0.075f, 0.125f}}, {"ch", {0.14089f, 0.19545f}}, {"d", {0.03139f, 0.095f}}, {"dh", {0.03043f, 0.0857f}},
    {"dy", {0.085f, 0.15f}}, {"f", {0.12f, 0.17244f}}, {"g", {0.05125f, 0.10326f}}, {"gy", {0.105f, 0.16f}}, {"h", {0.09f, 0.15106f}},
    {"hh", {0.06787f, 0.12106f}}, {"hy", {0.13f, 0.24f}}, {"j", {0.095f, 0.145f}}, {"jh", {0.0752f, 0.11878f}}, {"k", {0.08132f, 0.15028f}},
    {"ky", {0.115f, 0.18f}}, {"l", {0.065f, 0.13907f}}, {"m", {0.07f, 0.12442f}}, {"my", {0.11f, 0.16f}}, {"n", {0.05343f, 0.12346f}},
    {"ng", {0.083f, 0.17022f}}, {"ny", {0.115f, 0.2f}}, {"p", {0.07807f, 0.14039f}}, {"py", {0.14f, 0.2f}}, {"r", {0.05067f, 0.13315f}},
    {"ry", {0.095f, 0.135f}}, {"s", {0.11621f, 0.18181f}}, {"sh", {0.14998f, 0.20152f}}, {"t", {0.05791f, 0.12487f}}, {"th", {0.11025f, 0.16915f}},
    {"ts", {0.145f, 0.2f}}, {"ty", {0.075f, 0.12f}}, {"v", {0.06558f, 0.11261f}}, {"w", {0.07249f, 0.12173f}}, {"y", {0.06375f, 0.13144f}},
    {"z", {0.06858f, 0.12756f}}, {"zh", {0.10171f, 0.12531f}}, {"k_h", {0.14f, 0.19027f}}, {"p_h", {0.135f, 0.19f}}, {"s\\", {0.195f, 0.23189f}},
    {"s`", {0.18f, 0.22f}}, {"t_h", {0.16f, 0.205f}}, {"ts\\", {0.165f, 0.20766f}}, {"ts\\_h", {0.205f, 0.24694f}}, {"ts_h", {0.18521f, 0.23784f}},
    {"ts`", {0.155f, 0.19082f}}, {"ts`_h", {0.17f, 0.21327f}}, {"u@N+0", {0.06357f, 0.11718f}}, {"u@_n+0", {0.03643f, 0.10854f}},
    {"uAN+0", {0.04752f, 0.11343f}}, {"ua+0", {0.02601f, 0.08832f}}, {"uaI+0", {0.03739f, 0.0985f}}, {"ua_n+0", {0.03828f, 0.09458f}},
    {"uei+0", {0.0483f, 0.09761f}}, {"uo+0", {0.09277f, 0.18879f}}, {"x", {0.105f, 0.165f}}, {"yE_r+0", {0.10302f, 0.2118f}},
    {"y{_n+0", {0.09765f, 0.16814f}}, {"z`", {0.05946f, 0.14008f}},
};

double lone_onset(const std::string& name, int language, double learned) {
    if (name == "r" && language == 0) return 0.055f;
    auto range = OnsetRange.find(name);
    return range == OnsetRange.end() ? learned : std::clamp(static_cast<float>(learned), range->second.first, range->second.second);
}

bool rest_like(const Note& n) { return n.phonemes.size() == 1 && (n.phonemes[0] == "sil" || n.phonemes[0] == "br"); }

// The learned vowel offset of a note, scaled by the take's snap. Rests keep it, and a Japanese moraic nasal after a
// plain vowel may only come early.
double vowel_offset(std::span<const Note> notes, std::span<const float> outputs, size_t i, float snap) {
    float learned = static_cast<float>(t0(outputs[i * 3]));
    const Note& cur = notes[i];
    if (rest_like(cur)) return learned;
    if (i > 0 && !rest_like(notes[i - 1]) && cur.phonemes[0] == "N" && cur.language == 0) {
        const auto& before = notes[i - 1].phonemes;
        const std::string& nucleus = before[nucleus_index(before)];
        if (nucleus == "a" || nucleus == "i" || nucleus == "u" || nucleus == "e" || nucleus == "o") return std::min(learned, 0.f);
    }
    return learned * snap;
}

}

std::vector<Phoneme> phonemes(std::span<const Note> notes, std::span<const float> outputs, const StringMap<float>& weights, float snap) {
    std::vector<Entry> entries;
    entries.push_back({0, {"sil"}, -1, true, true, -100000.f, 0});
    float last_pitch = -100000.f;
    for (size_t i = 1; i < notes.size(); i++) {
        const auto& prev = notes[i - 1];
        const auto& cur = notes[i];
        const auto& ph = cur.phonemes;
        const auto& pp = prev.phonemes;
        int onset = nucleus_index(ph), pk = nucleus_index(pp), coda = static_cast<int>(pp.size()) - pk - 1;
        double v = cur.start + vowel_offset(notes, outputs, i, snap);
        double p = prev.start + vowel_offset(notes, outputs, i - 1, snap);
        double onset_duration = onset > 0 ? t1(outputs[i * 3 + 1]) : 0;
        if (onset == 1) onset_duration = lone_onset(ph[0], cur.language, onset_duration);
        double a = std::min((p + v) * 0.5, p + 0.06);
        double b = std::min((a + p) * 0.5, p + 0.05);
        double o = std::max(a, v - onset_duration);
        double c = std::max(b, o - t1(outputs[(i - 1) * 3 + 2]));
        float pitch = note_pitch(cur);
        int index = static_cast<int>(i);
        if (coda > 0) entries.push_back({c, {pp.begin() + pk + 1, pp.end()}, prev.language, false, false, last_pitch, index - 1});
        if (onset > 0) entries.push_back({o, {ph.begin(), ph.begin() + onset}, cur.language, true, false, pitch, index});
        if (cur.flag) entries.push_back({v, {"-"}, cur.language, true, true, pitch, index});
        else entries.push_back({v, {ph[onset]}, cur.language, onset == 0, true, pitch, index});
        last_pitch = pitch;
    }
    double end = notes.back().end;
    std::vector<Split> split;
    for (size_t i = 0; i < entries.size(); i++) {
        const auto& e = entries[i];
        int n = static_cast<int>(e.names.size());
        if (n == 1) {
            split.push_back({e.start, e.names[0], e.cls, e.note_start, e.nucleus, e.pitch, e.note});
            continue;
        }
        double span = (i + 1 < entries.size() ? entries[i + 1].start : end) - e.start;
        std::vector<double> w;
        for (const auto& name : e.names) {
            auto it = weights.find(name);
            w.push_back(it != weights.end() ? static_cast<double>(it->second) : span / n);
        }
        double total = 0;
        for (double x : w) total += x;
        double t = e.start;
        for (int k = 0; k < n; k++) {
            split.push_back({t, e.names[k], e.cls, k == 0 && e.note_start, k == n - 1 && e.nucleus, e.pitch, e.note});
            t += span / total * w[k];
        }
    }
    split[0].pitch = split[1].pitch;
    for (size_t i = 1; i < split.size(); i++) {
        if (split[i].pitch < -9999.f) split[i].pitch = split[i - 1].pitch;
    }
    split.back().cls = -1;
    std::vector<Phoneme> result;
    for (size_t i = 0; i < split.size(); i++) {
        const auto& s = split[i];
        Phoneme phoneme{s.start, i + 1 < split.size() ? split[i + 1].start : end, s.name, s.pitch, s.note_start, s.nucleus, s.cls, s.note};
        if (s.name == "sil" && i < split.size() - 1) {
            if (phoneme.duration() >= 1.0) {
                Phoneme sil = phoneme, br = phoneme;
                sil.end = phoneme.end - 0.6;
                br.start = phoneme.end - 0.6;
                br.name = "br";
                result.push_back(std::move(sil));
                result.push_back(std::move(br));
                continue;
            }
            phoneme.name = "br";
        }
        result.push_back(std::move(phoneme));
    }
    return result;
}

std::vector<Phoneme> run(const VtmgModel& model, std::span<const Note> notes, Take take) {
    int count;
    auto input = rows(notes, count);
    return phonemes(notes, model.forward(input, count, take.condition), model.consonant_weights(), take.snap);
}

std::vector<Phoneme> edit(std::span<const Phoneme> timed, std::span<const Note> notes, double tick) {
    constexpr double VsmRate = 44100.0 / 256;
    std::vector<Phoneme> result(timed.begin(), timed.end());
    std::vector<double> position(timed.size());
    for (size_t k = 0; k < timed.size(); k++) {
        double note_start = notes[timed[k].note].start;
        position[k] = note_start + tick * round_away((round_away(timed[k].start * VsmRate) / VsmRate - note_start) / tick);
    }
    for (size_t n = 0; n < notes.size(); n++) {
        const auto& ticks = notes[n].phoneme_ticks;
        if (!ticks) continue;
        std::vector<size_t> owned;
        for (size_t k = 0; k < timed.size(); k++) {
            if (timed[k].note == static_cast<int>(n)) owned.push_back(k);
        }
        double note_start = notes[n].start;
        auto tick_of = [&](double time) { return round_away((time - note_start) / tick); };
        auto floor_of = [&](double time) { return std::floor((time - note_start) / tick + 1e-9); };
        for (size_t j = 0; j < ticks->size(); j++) {
            if (!(*ticks)[j]) continue;
            int t = *(*ticks)[j];
            size_t k = owned[j];
            double lo = std::max(tick_of(position[k]) - 120, tick_of(0)), hi = tick_of(position[k]) + 120;
            if (k > 0) lo = std::max(lo, std::max(tick_of(position[k - 1]), floor_of(result[k - 1].start)) + 10);
            if (k + 1 < timed.size()) hi = std::min(hi, std::min(tick_of(position[k + 1]), floor_of(result[k + 1].start)) - 10);
            double start = note_start + std::clamp(static_cast<double>(t), std::min(lo, hi), hi) * tick;
            result[k].start = start;
            if (k > 0) result[k - 1].end = start;
        }
    }
    return result;
}

std::vector<Section> sections(std::span<const Phoneme> timed) {
    std::vector<Section> sections;
    std::vector<Phoneme> current;
    double origin = 0;
    for (size_t i = 0; i < timed.size(); i++) {
        Phoneme p = timed[i];
        if (p.name != "sil" || p.duration() <= 0.12) {
            double start = std::max(p.start - origin, 0.06);
            p.start = start;
            p.end -= origin;
            current.push_back(std::move(p));
            continue;
        }
        if (i != 0) {
            Phoneme cut = p;
            cut.start = p.start - origin;
            cut.end = p.start - origin + 0.06;
            current.push_back(std::move(cut));
            sections.push_back({origin, std::move(current)});
            current.clear();
        }
        if (i < timed.size() - 1) {
            origin = p.end - 0.06;
            p.start = 0;
            p.end = 0.06;
            current.push_back(std::move(p));
        }
    }
    if (!current.empty()) sections.push_back({origin, std::move(current)});
    return sections;
}

}
