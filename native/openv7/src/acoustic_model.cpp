#include "openv7/acoustic_model.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>

#include "openv7/model_file.hpp"
#include "openv7/networks.hpp"
#include "openv7/parallel.hpp"

namespace openv7 {

namespace {

constexpr int Content = AcousticModel::Content, Latent = AcousticModel::Latent;
constexpr int Embedding = AcousticModel::Embedding, Half = Latent / 2;
constexpr int PriorLookahead = 18, FlowLookahead = AcousticModel::Lead;
constexpr float RestPowerOffset = -0.1f;

namespace key {
constexpr std::string_view Core = "5be3f5d6495f68286523e230e2d0d9a4";
constexpr std::string_view Config = "a4ba655a061e6151f80574e6088492a0";
constexpr std::string_view Prior = "b4a5a1d9f51f573d714597f1e5e64f17";
constexpr std::string_view PriorIn = "4e413d16b05c7ba59548be3cc297e532";
constexpr std::string_view PriorNet = "6dbe9f75292d82b3cc6c57bd65089b20";
constexpr std::string_view PriorStats = "06c2415bac68d57801fa282fd7f3e4cb";
constexpr std::string_view Flow = "e0e43db818c66ddb9b1279d34cda58bf";
constexpr std::string_view Flows = "0c985aabc10c01b43408d0ff53115804";
constexpr std::string_view Causal = "8a2837b8c713bf735fb979e7c10c832a";
constexpr std::string_view SpeakerTable = "0008a48131e25653652fa2cf9068b033";
constexpr std::string_view PowerTable = "cac4b5706bf45852e032b539d4f7c6ea";
constexpr std::string_view Loudness = "a03da9dcf2cbd642fb8c70ef1abf1622";
constexpr std::string_view NoiseScale = "613c506530482141c881df8dd2539ba4";
constexpr std::string_view PitchRange = "6b78ce9af1743762545fa180158733ea";
constexpr std::string_view PitchRangeGlobal = "1982036396871edbf206dbde09710e55";
constexpr std::string_view VocoderFloor = "c141aee69982d610c6c43015916db111";
constexpr std::string_view PitchFloor = "3d9e6c232e03800e9c1f711264ec1aec";
constexpr std::string_view NoiseFilter = "a9bf3d13966a96507fac6b8dbe5445c8";
constexpr std::string_view NoiseStages = "19e9e4b2785009c4dc2ff312cfd55657";
constexpr std::string_view NoiseCutoff = "e93d780456a3e9175359af1496579ba6";
constexpr std::string_view NoiseRate = "7a4a7bd78c65d3cddff2767936fca48b";
constexpr std::string_view NoiseGain = "986ddb28aad10f69f04461b93b63c174";
constexpr std::string_view PowerPredictor = "3b4c84865651c9d431c9ee873790add3";
constexpr std::string_view PowerWeights = "bf8f726db227c3948fa85a567d9f2151";
constexpr std::string_view PowerIn = "6c7ae0d43872af976a10197789ea1a4f";
constexpr std::string_view PowerLayers = "987646cc1b7b3d17fdb85ccaeaed092e";
constexpr std::string_view PowerOut = "eab00536122b0de72350abcff81148a3";
constexpr std::string_view NetPre = "c0bed1538c8ef70693414f0686cf5895";
constexpr std::string_view NetLayers = "bbee70ae199728effffe9c6c617fb003";
constexpr std::string_view NetConv = "0a08c6f41140a73c33dd906627e0ba22";
constexpr std::string_view NetResSkip = "1385acebbf59f6b88dfc81a8119e4831";
constexpr std::string_view NetCond = "9447d7ed2eb03043221219338a67b87a";
constexpr std::string_view NetPost = "6a581d53c99681a4eb8b78693eb67a69";
constexpr std::string_view CouplingPre = "eedbb0e6fd15547ef093d893e7cf42f8";
constexpr std::string_view CouplingNet = "9e4170a67e795e687b0df130d8086421";
constexpr std::string_view CouplingLayers = "987646cc1b7b3d17fdb85ccaeaed092e";
constexpr std::string_view CouplingIn = "4fd7be386f8043b7cdcf1e69d16579c8";
constexpr std::string_view CouplingResSkip = "830bb9b50d0881b9373eb1baa7bf7313";
constexpr std::string_view CouplingCond = "6eaa6d5161e42effbaa006bb0cd3f587";
constexpr std::string_view CouplingPost = "dcef88c51681aa4ed5dee8a40b692534";
}

struct Dense {
    Dense(std::span<const float> weight, std::vector<float> bias, int rows, int cols)
        : matrix(weight, rows, cols), bias(std::move(bias)), rows(rows), cols(cols) {}
    Dense(json::Value node, int rows, int cols)
        : Dense(ModelFile::floats(node.get_property(keys::Weight)), ModelFile::floats(node.get_property(keys::Bias)), rows, cols) {}

    void apply(std::span<const float> x, std::span<float> y) const {
        std::copy(bias.begin(), bias.end(), y.begin());
        matrix.mul_add(x, y);
    }

    std::vector<float> apply(std::span<const float> x, int frames) const {
        std::vector<float> y(static_cast<size_t>(frames) * rows);
        parallel_for(frames, [&](int begin, int end) {
            for (int t = begin; t < end; t++) apply(x.subspan(static_cast<size_t>(t) * cols, cols), {y.data() + static_cast<size_t>(t) * rows, static_cast<size_t>(rows)});
        });
        return y;
    }

    PackedMatrix matrix;
    std::vector<float> bias;
    int rows, cols;
};

struct Conv {
    Conv(json::Value node, int outputs, int inputs, int kernel, int dilation, bool causal)
        : dense(pack(ModelFile::floats(node.get_property(keys::Weight)), outputs, inputs, kernel), ModelFile::floats(node.get_property(keys::Bias)), outputs,
                kernel * inputs),
          inputs(inputs), kernel(kernel), dilation(dilation), causal(causal) {}

    static std::vector<float> pack(std::span<const float> w, int outputs, int inputs, int kernel) {
        std::vector<float> packed(w.size());
        for (int o = 0; o < outputs; o++)
            for (int k = 0; k < kernel; k++)
                for (int c = 0; c < inputs; c++) packed[(static_cast<size_t>(o) * kernel + k) * inputs + c] = w[(static_cast<size_t>(o) * inputs + c) * kernel + k];
        return packed;
    }

    void apply(std::span<const float> x, int frames, int t, std::span<float> taps, std::span<float> y) const {
        int first = causal ? t - (kernel - 1) * dilation : t - kernel / 2 * dilation;
        for (int k = 0; k < kernel; k++) {
            int s = first + k * dilation;
            float* tap = taps.data() + static_cast<size_t>(k) * inputs;
            if (s < 0 || s >= frames) std::fill_n(tap, inputs, 0.f);
            else std::memcpy(tap, x.data() + static_cast<size_t>(s) * inputs, inputs * sizeof(float));
        }
        dense.apply(taps, y);
    }

    Dense dense;
    int inputs, kernel, dilation;
    bool causal;
};

struct WaveNet {
    WaveNet(json::Value section, int inputs, int hidden, int outputs, int cycle, int conditions)
        : hidden(hidden), pre(section.get_property(key::NetPre), hidden, inputs), post(section.get_property(key::NetPost), hidden, hidden),
          final(section.get_property(key::NetResSkip), outputs, hidden) {
        int i = 0;
        for (auto layer : section.get_property(key::NetLayers).enumerate_array()) {
            conv.emplace_back(layer.get_property(key::NetConv), 2 * hidden, hidden, 3, 1 << (i++ % cycle), false);
            res_skip.emplace_back(layer.get_property(key::NetResSkip), 2 * hidden, hidden);
            cond.emplace_back(layer.get_property(key::NetCond), 2 * hidden, conditions);
        }
    }

    // The engine starts its rings at zero and lets each layer answer for the frames its look-ahead already reaches,
    // so the frames before the stream start hold real values, not padding.
    std::vector<float> run(std::span<const float> x, std::span<const float> g, int frames) const {
        const int H = hidden, lead = PriorLookahead, total = frames + lead, conditions = cond[0].cols;
        std::vector<float> h(static_cast<size_t>(total) * H), cond_rows(static_cast<size_t>(total) * conditions);
        auto first = pre.apply(x, frames);
        for (size_t i = 0; i < first.size(); i++) h[static_cast<size_t>(lead) * H + i] = std::max(first[i], 0.f);
        std::copy(g.begin(), g.end(), cond_rows.begin() + static_cast<size_t>(lead) * conditions);
        std::vector<float> skip(h.size()), next(h.size());
        int reach = 0;
        for (size_t l = 0; l < conv.size(); l++) {
            reach += conv[l].dilation;
            int valid = lead - reach;
            std::fill_n(next.begin(), static_cast<size_t>(std::max(valid, 0)) * H, 0.f);
            parallel_for(total - valid, [&](int begin, int end) {
                std::vector<float> taps(3 * H), a(2 * H), c(2 * H), z(H), r(2 * H);
                for (int t = begin + valid; t < end + valid; t++) {
                    conv[l].apply(h, total, t, taps, a);
                    cond[l].apply({cond_rows.data() + static_cast<size_t>(t) * conditions, static_cast<size_t>(conditions)}, c);
                    for (int i = 0; i < 2 * H; i++) a[i] = std::clamp(a[i] + c[i], -8.f, 8.f);
                    for (int i = 0; i < H; i++) z[i] = native_math::sigmoid(a[i]) * native_math::tanh(a[H + i]);
                    res_skip[l].apply(z, r);
                    for (int i = 0; i < H; i++) {
                        next[static_cast<size_t>(t) * H + i] = (h[static_cast<size_t>(t) * H + i] + r[i]) * 0.70710677f;
                        skip[static_cast<size_t>(t) * H + i] += r[H + i];
                    }
                }
            });
            h.swap(next);
        }
        float scale = 1.f / std::sqrt(static_cast<float>(conv.size()));
        for (float& v : skip) v *= scale;
        auto y = post.apply(std::span<const float>(skip).subspan(static_cast<size_t>(lead) * H), frames);
        for (float& v : y) v = std::max(v, 0.f);
        return final.apply(y, frames);
    }

    int hidden;
    Dense pre, post, final;
    std::vector<Conv> conv;
    std::vector<Dense> res_skip, cond;
};

struct Coupling {
    static constexpr int H = 96;

    Coupling(json::Value section)
        : pre(section.get_property(key::CouplingPre), H, Half), cond(section.get_property(key::CouplingNet).get_property(key::CouplingCond),
                                                                    2 * H * static_cast<int>(section.get_property(key::CouplingNet).get_property(key::CouplingLayers).array_length()), Embedding),
          post(section.get_property(key::CouplingPost), Half, H) {
        auto layers = section.get_property(key::CouplingNet).get_property(key::CouplingLayers);
        size_t count = layers.array_length(), i = 0;
        for (auto layer : layers.enumerate_array()) {
            input.emplace_back(layer.get_property(key::CouplingIn), 2 * H, H, 5, 1, false);
            res_skip.emplace_back(layer.get_property(key::CouplingResSkip), ++i < count ? 2 * H : H, H);
        }
    }

    // `z` covers FlowLookahead frames before the stream start. Coupling `order` is first fed 8 frames later than the one
    // before it; ahead of that its rings are zero, and each layer again answers as far back as its look-ahead reaches.
    void reverse(std::vector<float>& z, std::span<const float> g, int total, int order) const {
        int first = FlowLookahead - 8 * order;
        for (int t = 0; t < total; t++) std::reverse(z.begin() + static_cast<size_t>(t) * Latent, z.begin() + static_cast<size_t>(t + 1) * Latent);
        std::fill_n(z.begin(), static_cast<size_t>(first) * Latent, 0.f);
        std::vector<float> gc(cond.rows);
        cond.apply(g, gc);
        std::vector<float> x0(static_cast<size_t>(total) * Half);
        for (int t = first; t < total; t++) std::copy_n(z.begin() + static_cast<size_t>(t) * Latent, Half, x0.begin() + static_cast<size_t>(t) * Half);
        auto h = pre.apply(x0, total);
        std::fill_n(h.begin(), static_cast<size_t>(first) * H, 0.f);
        std::vector<float> output(static_cast<size_t>(total) * H), next(h.size());
        for (size_t l = 0; l < input.size(); l++) {
            bool last = l == input.size() - 1;
            int valid = std::max(first - 2 * static_cast<int>(l + 1), 0);
            std::copy_n(h.begin(), static_cast<size_t>(valid) * H, next.begin());
            parallel_for(total - valid, [&](int begin, int end) {
                std::vector<float> taps(5 * H), a(2 * H), acts(H), r(2 * H);
                for (int t = begin + valid; t < end + valid; t++) {
                    input[l].apply(h, total, t, taps, a);
                    for (int i = 0; i < 2 * H; i++) a[i] = std::clamp(a[i] + (t >= first ? gc[l * 2 * H + i] : 0.f), -8.f, 8.f);
                    for (int i = 0; i < H; i++) acts[i] = native_math::tanh(a[i]) * native_math::sigmoid(a[H + i]);
                    res_skip[l].apply(acts, {r.data(), static_cast<size_t>(res_skip[l].rows)});
                    float* out = output.data() + static_cast<size_t>(t) * H;
                    if (last) {
                        for (int i = 0; i < H; i++) out[i] += r[i];
                    } else {
                        for (int i = 0; i < H; i++) {
                            next[static_cast<size_t>(t) * H + i] = h[static_cast<size_t>(t) * H + i] + r[i];
                            out[i] += r[H + i];
                        }
                    }
                }
            });
            if (!last) h.swap(next);
        }
        auto shift = post.apply(output, total);
        for (int t = std::max(first - 8, 0); t < total; t++)
            for (int i = 0; i < Half; i++) z[static_cast<size_t>(t) * Latent + Half + i] -= shift[static_cast<size_t>(t) * Half + i];
    }

    Dense pre, cond, post;
    std::vector<Conv> input;
    std::vector<Dense> res_skip;
};

struct PowerPredictor {
    static constexpr int H = 64, Inputs = Content + 3;

    explicit PowerPredictor(json::Value weights)
        : pre(weights.get_property(key::PowerIn), H, Inputs), final(weights.get_property(key::PowerOut), 1, H) {
        int i = 0;
        for (auto layer : weights.get_property(key::PowerLayers).enumerate_array()) layers.emplace_back(layer, H, H, 3, 1 << (i++ % 4), true);
        speakers = ModelFile::floats(weights.get_property(key::SpeakerTable).get_property(keys::Weight));
    }

    std::vector<float> run(std::span<const float> content, std::span<const float> pitch, int frames, int row) const {
        const float* speaker = speakers.data() + 2 * std::min<size_t>(row, speakers.size() / 2 - 1);
        std::vector<float> x(static_cast<size_t>(frames) * Inputs);
        for (int t = 0; t < frames; t++) {
            float* row = x.data() + static_cast<size_t>(t) * Inputs;
            std::copy_n(content.begin() + static_cast<size_t>(t) * Content, Content, row);
            row[Content] = pitch[t];
            row[Content + 1] = speaker[0];
            row[Content + 2] = speaker[1];
        }
        auto h = pre.apply(x, frames);
        std::vector<float> next(h.size());
        for (const auto& layer : layers) {
            parallel_for(frames, [&](int begin, int end) {
                std::vector<float> taps(3 * H);
                for (int t = begin; t < end; t++) {
                    std::span<float> y(next.data() + static_cast<size_t>(t) * H, H);
                    layer.apply(h, frames, t, taps, y);
                    for (float& v : y)
                        if (v < 0) v *= 0.2f;
                }
            });
            h.swap(next);
        }
        return final.apply(h, frames);
    }

    Dense pre, final;
    std::vector<Conv> layers;
    std::vector<float> speakers;
};

// Standard normals from MT19937 by the polar method, high-passed along time per latent channel.
class LatentNoise {
public:
    LatentNoise(int stages, float cutoff, float rate, float gain) : stages_(std::clamp(stages, 0, 4)), gain_(gain) {
        state_[0] = 0x5a5a1234;
        for (uint32_t i = 1; i < 624; i++) state_[i] = 1812433253u * (state_[i - 1] ^ (state_[i - 1] >> 30)) + i;
        if (!(cutoff > 0 && cutoff < rate * 0.5f)) stages_ = 0;
        float w = cutoff * 6.2831855f / rate, cs = std::cos(w), alpha = std::sin(w) / (0.70710677f * 2), a0 = alpha + 1;
        b0_ = (cs + 1) * 0.5f / a0;
        b1_ = -(cs + 1) / a0;
        a1_ = cs * -2 / a0;
        a2_ = (1 - alpha) / a0;
    }

    void frame(std::span<float> out) {
        for (int c = 0; c < Latent; c++) {
            float x = normal();
            for (int k = 0; k < stages_; k++) {
                auto& s = filter_[c][k];
                float y = x * b0_ + s[0];
                s[0] = (x * b1_ - y * a1_) + s[1];
                s[1] = x * b0_ - y * a2_;
                x = y;
            }
            out[c] = stages_ > 0 ? x * gain_ : x;
        }
    }

private:
    float normal() {
        if (has_spare_) {
            has_spare_ = false;
            return spare_;
        }
        float u1, u2, s;
        do {
            u1 = static_cast<float>(word() >> 8) * 5.9604645e-08f * 2 - 1;
            u2 = static_cast<float>(word() >> 8) * 5.9604645e-08f * 2 - 1;
            s = u2 * u2 + u1 * u1;
        } while (s >= 1 || u1 == 0 || u2 == 0);
        float m = std::sqrt(std::log(s) * -2 / s);
        spare_ = m * u2;
        has_spare_ = true;
        return m * u1;
    }

    uint32_t word() {
        if (index_ >= 624) {
            for (int k = 0; k < 624; k++) {
                uint32_t y = (state_[k] & 0x80000000u) | (state_[(k + 1) % 624] & 0x7fffffffu);
                state_[k] = state_[(k + 397) % 624] ^ (y >> 1) ^ ((y & 1) ? 0x9908b0dfu : 0u);
            }
            index_ = 0;
        }
        uint32_t v = state_[index_++];
        v ^= v >> 11;
        v ^= (v << 7) & 0x9d2c5680u;
        v ^= (v << 15) & 0xefc60000u;
        return v ^ (v >> 18);
    }

    std::array<uint32_t, 624> state_;
    int index_ = 624, stages_;
    float gain_, b0_, b1_, a1_, a2_, spare_ = 0;
    bool has_spare_ = false;
    std::array<std::array<std::array<float, 2>, 4>, Latent> filter_{};
};

float hz_of(float cents) { return 440.f * std::pow(2.f, cents / 1200.f); }

}

struct AcousticModel::Weights {
    Weights(json::Value root, json::Value core, json::Value prior_section)
        : prior_in(prior_section.get_property(key::PriorIn), 96, Content), prior(prior_section.get_property(key::PriorNet), 96, 128, 96, 4, Conditions),
          prior_stats(prior_section.get_property(key::PriorStats), 2 * Latent, 96),
          power(root.get_property(key::PowerPredictor).get_property(key::PowerWeights)),
          speakers(ModelFile::floats(core.get_property(key::SpeakerTable).get_property(keys::Weight))),
          power_table(ModelFile::floats(core.get_property(key::PowerTable).get_property(keys::Weight))),
          loudness(ModelFile::floats(core.get_property(key::Loudness))) {
        auto config = root.get_property(key::Config);
        noise_scale = config.get_property(key::NoiseScale).get_single();
        auto filter = config.get_property(key::NoiseFilter);
        noise_stages = filter.get_property(key::NoiseStages).get_int32();
        noise_cutoff = filter.get_property(key::NoiseCutoff).get_single();
        noise_rate = filter.get_property(key::NoiseRate).get_single();
        noise_gain = filter.get_property(key::NoiseGain).get_single();
        auto range = root.get_property(key::PitchRange).get_property(key::PitchRangeGlobal);
        json::Value v;
        if (range.try_get_property(key::VocoderFloor, v)) vocoder_floor_hz = hz_of(v.get_single());
        if (range.try_get_property(key::PitchFloor, v)) pitch_floor = std::max(v.get_single(), -3600.f);
        for (auto section : core.get_property(key::Flow).get_property(key::Flows).enumerate_array()) flows.emplace_back(section);
        std::reverse(flows.begin(), flows.end());
    }

    Dense prior_in;
    WaveNet prior;
    Dense prior_stats;
    std::vector<Coupling> flows;
    PowerPredictor power;
    std::vector<float> speakers, power_table, loudness;
    float noise_scale, noise_cutoff, noise_rate, noise_gain;
    int noise_stages;
    float vocoder_floor_hz = 150.f, vocoder_ceiling_hz = 880.f, pitch_floor = -3600.f, pitch_ceiling = 1200.f;
};

AcousticModel::AcousticModel(json::Value timbre) {
    auto core = timbre.get_property(key::Core);
    if (timbre.get_property(key::Config).get_property(key::Flow).get_property(key::Causal).get_boolean())
        throw InvalidDataError("This timbre model uses causal flows, which VOCALOID7 voices do not.");
    w_ = std::make_unique<Weights>(timbre, core, core.get_property(key::Prior));
}

AcousticModel::~AcousticModel() = default;

int AcousticModel::speakers() const { return static_cast<int>(w_->speakers.size()) / Embedding; }

float AcousticModel::loudness_db(int speaker) const { return w_->loudness.at(speaker); }

AcousticModel::Frames AcousticModel::run(std::span<const float> content, std::span<const float> cents, std::span<const int> phonemes,
                                         std::span<const float> control, int speaker, float lead_cents) const {
    const auto& w = *w_;
    const int n = static_cast<int>(cents.size()), total = n + Lead;
    if (speaker < 0 || speaker >= speakers()) throw InvalidDataError("Speaker row " + std::to_string(speaker) + " is outside the timbre model.");
    std::span<const float> embedding(w.speakers.data() + static_cast<size_t>(speaker) * Embedding, Embedding);
    auto unit = [](float c) { return std::clamp((c + 3600.f) / 4800.f, 0.f, 1.f); };
    auto rest = [&](int t) { return phonemes[t] == 0 || phonemes[t] == 1; };
    auto power_row = [&](float p) { return w.power_table.begin() + std::clamp(static_cast<int>(std::floor(50 * p)), 0, 49) * 8; };

    std::vector<float> pitch01(n), dynamics(n);
    for (int t = 0; t < n; t++) {
        pitch01[t] = unit(cents[t]);
        dynamics[t] = control[t] * (control[t] >= 0 ? 0.18f : 0.24f);
    }
    auto predicted = w.power.run(content, pitch01, n, speaker);
    auto power = [&](float predicted_power, int t) {
        float p = std::clamp(predicted_power + dynamics[t], 0.f, 1.f);
        return rest(t) ? std::clamp(p + RestPowerOffset, 0.f, 1.f) : p;
    };

    // The prior sees the raw prediction for the frames the engine consumes while it warms up.
    std::vector<float> cond(static_cast<size_t>(n) * Conditions);
    for (int t = 0; t < n; t++) {
        cond[static_cast<size_t>(t) * Conditions] = pitch01[t];
        std::copy_n(power_row(t < PriorLookahead ? predicted[t] : power(predicted[t], t)), 8, cond.begin() + static_cast<size_t>(t) * Conditions + 1);
    }
    auto x = w.prior_in.apply(content, n);
    float gain = std::sqrt(96.f);
    for (float& v : x) {
        v *= gain;
        if (v < 0) v *= 0.1f;
    }
    auto stats = w.prior_stats.apply(w.prior.run(x, cond, n), n);

    std::vector<float> z(static_cast<size_t>(total) * Latent);
    LatentNoise noise(w.noise_stages, w.noise_cutoff, w.noise_rate, w.noise_gain);
    std::array<float, Latent> draw;
    for (int t = 0; t < n; t++) {
        float* row = z.data() + static_cast<size_t>(t + Lead) * Latent;
        const float* s = stats.data() + static_cast<size_t>(t) * 2 * Latent;
        std::copy_n(s, Latent, row);
        if (!(w.noise_scale > 0)) continue;
        noise.frame(draw);
        for (int c = 0; c < Latent; c++) row[c] += native_math::exp(s[Latent + c]) * w.noise_scale * draw[c];
    }
    for (size_t i = 0; i < w.flows.size(); i++) w.flows[i].reverse(z, embedding, total, static_cast<int>(i));

    Frames result;
    result.condition.resize(static_cast<size_t>(total) * Width);
    result.hz.resize(total);
    result.hz_unclamped.resize(total);
    result.level_db.resize(total);
    for (int f = 0; f < total; f++) {
        int t = std::max(f - Lead, 0);
        float predicted_power = f < Lead + PriorLookahead ? 0.f : predicted[t], pitch = f < Lead ? lead_cents : cents[t];
        float* row = result.condition.data() + static_cast<size_t>(f) * Width;
        std::copy_n(z.begin() + static_cast<size_t>(f) * Latent, Latent, row);
        row[Latent] = unit(std::clamp(pitch, w.pitch_floor, w.pitch_ceiling));
        std::copy_n(power_row(f < Lead ? 0.f : power(predicted_power, t)), 8, row + Latent + 1);
        std::copy(embedding.begin(), embedding.end(), row + Latent + Conditions);
        float hz = hz_of(pitch);
        result.hz_unclamped[f] = hz;
        result.hz[f] = hz >= 40.f ? std::clamp(hz, w.vocoder_floor_hz, w.vocoder_ceiling_hz) : hz;
        result.level_db[f] = -50.f * (std::clamp(predicted_power, 0.f, 1.f) - predicted_power);
    }
    return result;
}

}
