#include "openv7/voice.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <filesystem>
#include <functional>
#include <future>

#include "openv7/frame_driver.hpp"
#include "openv7/frame_synth.hpp"
#include "openv7/model_file.hpp"
#include "openv7/networks.hpp"
#include "openv7/parallel.hpp"
#include "openv7/score_features.hpp"
#include "openv7/speex_resampler.hpp"
#include "openv7/style_pitch.hpp"
#include "openv7/timing.hpp"
#include "openv7/vsm_pitch.hpp"
#include "openv7/vtmg_model.hpp"

namespace openv7 {

namespace fs = std::filesystem;

namespace {

constexpr double PrerollSeconds = 0.5;
constexpr int Hop = FrameSynth::Hop;
// The editor's gain curves trail the audio by this much, plus the frame they take to settle.
constexpr int GainLag = 128;
constexpr std::string_view FrontendKey = "6dbe9f75292d82b3cc6c57bd65089b20", SpeakerNamesKey = "1a314735bf3ab7b6a72db7427319eb09";

int to_frame(double seconds) { return static_cast<int>(round_away(seconds * 200)); }

int resampled(size_t samples) { return static_cast<int>(std::ceil(static_cast<double>(samples) * Voice::SampleRate / FrameSynth::SampleRate)); }

int language_row(int language) {
    switch (language) {
        case 0: return 0;
        case 1: return 1;
        case 4: return 2;
        default: throw InvalidDataError("The native language must be 0 (JA), 1 (EN) or 4 (ZH).");
    }
}

template <class F>
auto parallel_map(size_t count, F&& f) {
    std::vector<decltype(f(size_t{}))> results(count);
    parallel_for(static_cast<int>(count), [&](int begin, int end) {
        for (int i = begin; i < end; i++) results[i] = f(i);
    });
    return results;
}

// The editor bends a control around a voice type's centre with two quadratic Bezier arcs, so that the control's zero
// lands on the centre while its ends stay put.
class CentredControl {
public:
    CentredControl(float low, float high, float centre) : low_(low), high_(high), centre_(centre) {
        float h = 0.5f * std::min(high, -low);
        handle_ = h;
        if (centre > 0) {
            float t = (high - centre) / high;
            upper_ = (t * h + centre) * t + (1 - t) * high;
            lower_ = 2 * centre - upper_;
        } else {
            float t = (low - centre) / low;
            lower_ = (-h * t + centre) * t + (1 - t) * low;
            upper_ = 2 * centre - lower_;
        }
    }

    float operator()(float x) const {
        if (std::abs(centre_) < 1e-6f) return x;
        if (x <= 0) {
            float u = solve(low_ + 2 * handle_, -2 * handle_ - 2 * low_, low_ - x);
            return (1 - u) * (1 - u) * low_ + 2 * u * (1 - u) * lower_ + u * u * centre_;
        }
        float u = solve(high_ - 2 * handle_, 2 * handle_, -x);
        return (1 - u) * (1 - u) * centre_ + 2 * u * (1 - u) * upper_ + u * u * high_;
    }

private:
    static float solve(float a, float b, float c) {
        if (std::abs(a) < 1e-6f) return std::clamp(-c / b, 0.f, 1.f);
        float root = std::sqrt(std::max(b * b - 4 * a * c, 0.f)), u = (root - b) / (2 * a);
        if (u < -1e-6f || u > 1.000001f) u = (-b - root) / (2 * a);
        return std::clamp(u, 0.f, 1.f);
    }

    float low_, high_, centre_, handle_, lower_, upper_;
};

float signed_unit(int value) { return value > 0 ? static_cast<float>(value) / 63.f : static_cast<float>(value) / 64.f; }

// Air above zero thins the harmonic channel, air below zero the aperiodic one; each is gone at the far end.
float harmonic_gain(float air) {
    if (air <= 0) return 1.f;
    if (air < 1.5079365f) return std::pow(10.f, -air / 1.5079365f);
    return (1.5873016f - air) * 0.1f / 0.079365134f;
}

float aperiodic_gain(float air) {
    if (air >= 0) return 1.f;
    if (air > -1.484375f) return std::pow(10.f, air / 1.484375f);
    return (air + 1.5625f) * 0.1f / 0.078125f;
}

float breath_amount(float air) { return air >= 0 ? std::min(air / 1.5079365f, 1.f) : std::max(air / 1.484375f, -1.f); }

std::optional<std::vector<int>> curve(const Score& score, std::string_view name, int frames, const std::function<double(int64_t)>& time) {
    if (!score.controllers) return std::nullopt;
    for (const auto& controller : *score.controllers) {
        if (controller.name != name) continue;
        std::vector<int> result(frames);
        size_t count = controller.events.size();
        int64_t e = -1;
        for (int f = 0; f < frames; f++) {
            while (e + 1 < static_cast<int64_t>(count) && time(controller.events[e + 1].tick) <= f / 200.0) e++;
            result[f] = controller.events.at(e < 0 ? 0 : e).value;
        }
        return result;
    }
    return std::nullopt;
}

struct SectionVectors {
    int origin;
    int frames;
    std::vector<float> vec;
};

}

struct Voice::Impl {
    Impl(const std::string& directory, const VoiceOptions& options)
        : manifest(Manifest::load(directory)), type(options.voice_type.empty() ? manifest.voice_types.front() : manifest.voice_type(options.voice_type)),
          timbre(ModelFile::load(model_path(directory, type.timbre_model, ".vtb2"))), frontend(timbre.root().get_property(FrontendKey)),
          table(score_features::table(frontend)), has_flap(table.contains("4")), pitch(ModelFile::load(model_path(directory, type.pitch_model, ".vpit")).root()),
          timing(VtmgModel::load(model_path(directory, type.timing_model, ".vtmg"))), synth(timbre.root()),
          speaker(options.speaker.value_or(type.timbre_row)), pitch_row(options.speaker.value_or(type.pitch_row)),
          native_row(language_row(options.native_language)), air(-1.5625f, 1.5873016f, signed_unit(std::clamp(type.param_air, -100, 100))),
          character(-0.3f, 0.3f, 0.3f * frame_driver::bipolar(type.param_char, -64, 63)) {
        if (speaker < 0 || speaker >= synth.speakers()) throw InvalidDataError("The timbre model has no row " + std::to_string(speaker) + ".");
    }

    static std::string model_path(const std::string& directory, const std::string& name, std::string_view extension) {
        fs::path path = (fs::path(directory) / (name + std::string(extension))).lexically_normal();
        if (!fs::exists(path)) throw InvalidDataError("The voice needs " + path.string() + ", which is missing.");
        return path.string();
    }

    std::vector<Phoneme> time(std::span<const Note> notes, int take, double tick) const {
        return timing::edit(timing::run(timing, notes, timing::Takes[native_row][take]), notes, tick);
    }

    // The engine has the two classes swapped and takes the Japanese r as a flap.
    std::vector<Phoneme> engine_phonemes(std::span<const Phoneme> timed) const {
        auto phonemes = score_features::merge_dashes(timed);
        for (auto& p : phonemes) {
            if (has_flap && p.name == "r" && p.cls == 0) p.name = "4";
            p.cls = p.cls == 0 ? 1 : p.cls == 1 ? 0 : p.cls;
        }
        return phonemes;
    }

    SectionVectors frame_vectors(const timing::Section& section) const {
        auto phonemes = engine_phonemes(section.phonemes);
        SectionVectors s;
        int width;
        auto rows = score_features::frame_rows(frontend, phonemes, s.frames, width);
        auto encoded = GatedStack(frontend.get_property(keys::Encoder), width, 64, 40).run_aligned(rows, s.frames);
        auto records = score_features::frame_records(table, phonemes);
        s.vec.resize(static_cast<size_t>(s.frames) * FrameSynth::VectorWidth);
        for (int f = 0; f < s.frames; f++) {
            float* row = s.vec.data() + static_cast<size_t>(f) * FrameSynth::VectorWidth;
            std::memcpy(row, &records[static_cast<size_t>(f) * 3 * score_features::RecordWidth], 7 * sizeof(float));
            std::memcpy(row + 7, &encoded[static_cast<size_t>(f) * 40], 40 * sizeof(float));
        }
        s.origin = to_frame(section.origin);
        return s;
    }

    std::vector<float> f0(std::span<const Note> notes, std::span<const Phoneme> timed, const std::vector<timing::Section>& sections,
                          const PitchEdit* edit) const {
        int part_frames = to_frame(notes.back().end);
        std::vector<float> pitch_part(part_frames, vsm_pitch::Gap), residual_part(part_frames, vsm_pitch::Gap);
        auto curves = parallel_map(sections.size(), [&](size_t i) { return pitch.run(sections[i].phonemes, pitch_row); });
        for (size_t i = 0; i < sections.size(); i++) {
            int at = to_frame(sections[i].origin);
            int n = std::min(static_cast<int>(curves[i].f0.size()), part_frames - at);
            std::copy_n(curves[i].f0.begin(), n, pitch_part.begin() + at);
            std::copy_n(curves[i].residual.begin(), n, residual_part.begin() + at);
        }
        return vsm_pitch::f0_curve(pitch_part, residual_part, vsm_pitch::pitch_notes(notes, timed), part_frames, type.vibrato_gain, edit);
    }

    Manifest manifest;
    VoiceType type;
    ModelFile timbre;
    json::Value frontend;
    PhonemeTable table;
    bool has_flap;
    StylePitch pitch;
    VtmgModel timing;
    FrameSynth synth;
    int speaker, pitch_row, native_row;
    CentredControl air, character;
};

Voice::Voice(const std::string& directory, const VoiceOptions& options) : impl_(std::make_unique<Impl>(directory, options)) {}

Voice::~Voice() = default;

const Manifest& Voice::manifest() const { return impl_->manifest; }

std::vector<std::string> Voice::speakers() const {
    std::vector<std::string> names(impl_->synth.speakers());
    for (auto m : impl_->frontend.get_property(SpeakerNamesKey).enumerate_object()) names.at(m.value.get_int32()) = m.name;
    return names;
}

RenderResult Voice::render(const Score& score) const {
    const Impl& v = *impl_;
    validate_score(score);
    double tick = 60.0 / (score.tempoBpm * 480);
    auto time = [&](int64_t t) { return PrerollSeconds + t * tick; };
    auto notes = build_notes(score, tick).notes;
    auto timed = v.time(notes, score.take, tick);
    double end = notes.back().end;
    int part_frames = to_frame(end);
    std::optional<PitchEdit> pitch_edit;
    if (score.pitch) pitch_edit = PitchEdit{score.pitchTicks.value(), *score.pitch, tick, PrerollSeconds};
    Controls controls;
    controls.expression = curve(score, "Expression", part_frames, time);
    controls.dynamics = curve(score, "Dynamics", part_frames, time);
    controls.air = curve(score, "S5Air", part_frames, time);
    controls.character = curve(score, "S5Character", part_frames, time);
    std::vector<TimeSpan> breaths;
    if (score.breaths)
        for (const auto& b : *score.breaths)
            if (b.durationTick > 0) breaths.push_back({time(b.startTick), time(b.startTick + b.durationTick)});

    auto sections = timing::sections(timed);
    auto f0_task = std::async(std::launch::async, [&] { return v.f0(notes, timed, sections, pitch_edit ? &*pitch_edit : nullptr); });
    auto vectors = parallel_map(sections.size(), [&](size_t i) { return v.frame_vectors(sections[i]); });
    auto part_f0 = f0_task.get();

    bool with_breaths = !breaths.empty();
    auto gate = frame_driver::gate(timed, part_frames, false);
    std::vector<float> breath_gate;
    if (with_breaths) breath_gate = frame_driver::gate(timed, part_frames, true);
    auto ramps = frame_driver::expression_ramps(frame_driver::amplitude_spans(notes, timed), part_frames);
    int expression_k = v.type.param_exp * 60 - 3000;
    auto cents_at = [&](int f) { return std::clamp(part_f0[f], -6900.f, 6200.f); };
    auto air_at = [&](int f) { return v.air(signed_unit(std::clamp(controls.air_at(f), -100, 100))); };

    struct Placed {
        int offset;
        std::vector<float> samples;
    };
    auto outputs = parallel_map(vectors.size(), [&](size_t index) {
        const auto& s = vectors[index];
        auto at = [&](int f) { return std::min(std::clamp(f, 0, s.frames - 1) + s.origin, part_frames - 1); };
        std::vector<float> cents(s.frames), control(s.frames), warp(s.frames), breath(s.frames);
        for (int f = 0; f < s.frames; f++) {
            cents[f] = cents_at(at(f));
            control[f] = frame_driver::control(controls.expression_at(at(f)), expression_k, ramps[at(f)]);
            warp[f] = v.character(0.3f * frame_driver::bipolar(controls.character_at(at(f)), -64, 63));
            breath[f] = breath_amount(air_at(at(f)));
        }
        auto channels = v.synth.run({s.vec, cents, control, warp, breath, cents_at(0)}, v.speaker);

        int start = s.origin * Hop;
        size_t produced = channels.harmonic.size();
        std::vector<float> section(index == vectors.size() - 1 ? static_cast<size_t>(part_frames) * Hop - start : produced);
        struct Gains {
            float harmonic, aperiodic, dynamics, gate, breath_gate;
        };
        auto gains = [&](int f) {
            float air = air_at(at(f));
            return Gains{harmonic_gain(air), aperiodic_gain(air), frame_driver::dynamics_gain(controls.dynamics_at(at(f)), v.type.param_dyn), gate[at(f)],
                         with_breaths ? breath_gate[at(f)] : 0.f};
        };
        Gains previous = gains(0);
        for (int call = 0; call * Hop - GainLag < static_cast<int>(std::min(section.size(), produced)); call++) {
            Gains current = gains(call - 1);
            for (int i = 0; i < Hop; i++) {
                int j = call * Hop - GainLag + i;
                if (j < 0 || j >= static_cast<int>(std::min(section.size(), produced))) continue;
                float t = static_cast<float>(i) / Hop;
                auto blend = [&](float Gains::*member) { return previous.*member != current.*member ? lerp(previous.*member, current.*member, t) : current.*member; };
                float y = blend(&Gains::harmonic) * channels.harmonic[j] + blend(&Gains::aperiodic) * channels.aperiodic[j];
                y *= blend(&Gains::dynamics);
                float dry = y * blend(&Gains::gate);
                if (with_breaths) {
                    float wet = y * blend(&Gains::breath_gate);
                    for (const auto& span : breaths) {
                        int b = static_cast<int>(round_even(span.start * FrameSynth::SampleRate)), e = static_cast<int>(round_even(span.end * FrameSynth::SampleRate));
                        int position = start + j, ramp = std::min(320, (e - b) / 2);
                        if (position < b || position >= e) continue;
                        float w = ramp == 0 ? 1.f : std::min(1.f, std::min(position - b, e - 1 - position) / static_cast<float>(ramp));
                        dry += w * (wet - dry);
                    }
                }
                section[j] = dry;
            }
            previous = current;
        }
        return Placed{resampled(static_cast<size_t>(start)),
                      speex_resampler::resample(section, FrameSynth::SampleRate, SampleRate, resampled(section.size()))};
    });

    size_t length = static_cast<size_t>(round_away(end * SampleRate));
    for (const auto& o : outputs) length = std::max(length, o.offset + o.samples.size());
    RenderResult result;
    result.samples.resize(length);
    for (const auto& o : outputs)
        for (size_t j = 0; j < o.samples.size(); j++) result.samples[o.offset + j] += o.samples[j];
    result.pitch.frameMs = 5;
    result.pitch.pitches.reserve(part_f0.size());
    for (float c : part_f0) result.pitch.pitches.push_back(c == vsm_pitch::Gap ? -1.f : (c + 6900.f) / 100.f);
    return result;
}

std::vector<std::vector<int>> Voice::phoneme_positions(const Score& score) const {
    validate_score(score);
    constexpr double VsmRate = 44100.0 / 256;
    double tick = 60.0 / (score.tempoBpm * 480);
    auto built = build_notes(score, tick);
    auto timed = impl_->time(built.notes, score.take, tick);
    std::vector<std::vector<int>> positions;
    for (size_t i = 0; i < score.notes.size(); i++) {
        std::vector<const Phoneme*> own;
        for (const auto& p : timed)
            if (p.note == built.index[i]) own.push_back(&p);
        double start = built.notes[built.index[i]].start;
        auto to_tick = [&](double t) { return static_cast<int>(round_away((round_away(t * VsmRate) / VsmRate - start) / tick)); };
        std::vector<const Phoneme*> entered;
        for (size_t k = 0; k < own.size(); k++)
            if (!(k > 0 && own[k]->name == "br" && own[k - 1]->name == "sil")) entered.push_back(own[k]);
        const auto& sources = built.sources[i];
        std::vector<int> row;
        for (size_t k = 0; k < entered.size(); k++)
            if (k == 0 || sources.at(k) != sources.at(k - 1)) row.push_back(to_tick(entered[k]->start));
        row.push_back(to_tick(own.back()->end));
        positions.push_back(std::move(row));
    }
    return positions;
}

}
