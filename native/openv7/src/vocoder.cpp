#include "openv7/vocoder.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <limits>

#include "openv7/fft.hpp"
#include "openv7/model_file.hpp"
#include "openv7/networks.hpp"
#include "openv7/parallel.hpp"

namespace openv7 {

namespace {

constexpr int Rate = Vocoder::SampleRate, Hop = Vocoder::Hop, Fft = 1024, Bins = 513, Wide = 520, Classes = 4;
constexpr int Ch = 32, Hidden = 64, Stages = 4, PerStage = 2, Kernel = 7, Reach = Kernel / 2, Planes = 11, Heads = 10;
constexpr int AnalysisDelay = 5, Chunk = 48;
constexpr int Widths[Stages] = {520, 260, 130, 65};
constexpr float LnEps = 1e-6f, NoiseScale = 0.01f, ThresholdHz = 133.34f + 25.f, GateFloor = 0.1f;
constexpr double LowpassHz = 1000;

static_assert(Vocoder::Lookahead == Stages * PerStage * Reach);

namespace key {
constexpr std::string_view Core = "5be3f5d6495f68286523e230e2d0d9a4";
constexpr std::string_view Section = "154c806ba4d274fad9c7484acdc1779e";
constexpr std::string_view Config = "a4ba655a061e6151f80574e6088492a0";
constexpr std::string_view CausalBlocks = "fde4054ae9d99cb5ab3cec9c8464d465";
constexpr std::string_view Tensors = "43726e4ce752ea6cc300dc2fca3e8372";
constexpr std::string_view TensorData = "0ed3f4c15ca6d021d59b2b1038226a7f";
constexpr std::string_view ProjectionWeight = "ec11b303f970a26f120dbdc08eef0e4b";
constexpr std::string_view ProjectionBias = "f3ed5720436ec94621b59a467af2ad49";
constexpr std::string_view StemWeight = "dd8f659ac91cbd5ef58ebd6ed786339e";
constexpr std::string_view StemNormWeight = "6121c88871cfb21dab889701aef1922a";
constexpr std::string_view StemNormBias = "f860a37573c14d61e3a339d70eadd90f";
constexpr std::string_view FinalNormWeight = "d55956a69b51b6f6dd43bd0cc2467bcf";
constexpr std::string_view FinalNormBias = "bf96a6e83ab8bb7d33509f2d3a1a348f";
constexpr std::string_view HeadAWeight = "051fe4a0e8e7e92c3c8791bd28f24da8";
constexpr std::string_view HeadABias = "3a9561654ca2e128021a59d14813a88f";
constexpr std::string_view HeadBWeight = "61ef9b49f8fe353fe0d586220366ce92";
constexpr std::string_view HeadBBias = "0128c19d610695f96c546cb8e04839fd";
constexpr std::string_view Down[3][2] = {{"df046af48cc4ee1a7c4e19bf5ca56393", "c3d133918cd850510369fb60a88ef3f2"},
                                         {"71e41c862d3bbf03ea35c2d79c6c155a", "2af1e6a511f0619d0663d5839c3d765a"},
                                         {"d118775fc1f3a7dfdacb4a0152c90a71", "18376bdfab9e577289bf3e2035c12e24"}};
constexpr std::string_view Up[3][2] = {{"ec08ca0fc855e98713bf187c2f512695", "c421b5b1e692490d409f4d207f0bc0af"},
                                       {"2a108b083af585a47e2e2fa02ca2ed3c", "ec05f600a222ac4dc04f61ea42c1c7fd"},
                                       {"7dde778a3aef086e3f200391131a03aa", "6adc7ef02d1f4145b8f9462c6e055468"}};
// Per block: layer scale, depthwise kernel, norm weight, norm bias, expand weight, expand bias, reduce weight, reduce bias.
constexpr std::string_view Blocks[Stages * PerStage][8] = {
    {"64bd498ceb9692194e89336e38535fbb", "8abf41425bad2554193a661080753070", "36dd5b75d38a5b3dfe3805db6cddb63d", "778daaef71320c69cab546db59bafbf3",
     "2be3c647a25538e9536d6757202f82c4", "135887eb4ccd6fe76c02f50cd4136bfe", "95163c06f04036f8bc060bc46f080a2b", "5fbd15e46a32df16513dd0a946c7e441"},
    {"618d5833c02b39af0ca94f3e179a6e27", "fbaf01274f7d7328e85fe2606636e54a", "4146a9890f80b0e466efaad297040ace", "36be567ee41552defe67342665462a18",
     "de282d6c923b674399f1c1c72c628baf", "331bcb363ac37635e09bbf49465fce07", "6aea11b3bfb6872be87637dbb3d565ec", "8f07de84219e72944da87cec6ed1e329"},
    {"8afa9aa13ccaebc07385c3bcf1d05a46", "78ab983f61c5c58ff84d45113026ad8a", "0e97b335eca2d346c757e3410fb4180c", "c4f5f1d08c007b8c3163b38fbe6d7411",
     "b1465ea6660173b4a49fc88d6cebf333", "7674c8681480dc34260d17042649238c", "67372791373089d17d460a7bd030ec1e", "ae16d33318e89dcea06e6fbf0d160163"},
    {"2b773c5e9c68efefbd4972040f84f0c8", "0f551cb9b37ff307437be80b2f80961d", "7517590eeef10c40c4ee0e48e597f3fd", "e39a3c39836a1e0faf59da6783841ea0",
     "a15cd1ac0be5abbba27a53fe03786820", "bd81ba739a9e44aee0ddfeb881be711a", "f0d02899d01cfb0efd5f2e6a06a550ad", "3b47b1151b78baefc8e68dbfb09eb3a1"},
    {"13c0375847aa6ad9788a73cf71a4dade", "771075dad8a161731f1ec7849ffccccc", "15b41b328bb4aa3f2a8935e4a270407f", "5c25c8dd335e1dbe89db3e62d15a5955",
     "207f5586069747df3328b61d143fd74c", "3d4183d6d0af36f1a05079ae5bacf5c4", "aec7b5500e3262add4f57ee5de9abe7d", "15270cd102eae9cca7e434d40d1c2472"},
    {"42be1806ecd6ed716e3ae096f27e6b4a", "0beaee9f704f4ac85d8f87a10cfeadc1", "0c5abbc7260dc62397be78aa9d085e1f", "8290915c5ce891220d1c05dd9f1721a5",
     "633af40060c0bd27f5637d7a495522a6", "7fef04e53887aedced3b65f9ba776f9d", "c8f5f8fcf6264e899af565d76ec8f306", "6c727933c8fafba4e41da5f80547c8e6"},
    {"41d59043f468b3a742e8e31cd79cfd27", "b639196457944060e60e66b234e2a5e1", "9b88ad439704ac9bd8863c32b5f7df02", "550ad26a29b9ca4ea07fe88dd6da8c16",
     "763f264fbcf91eb0ee4f198e3c7668f4", "b890f396f8087a6cb069b6a16e404d4f", "cc871bacb5c0b026f2506cafe3c8b361", "018084cc55995b2f418513aa90421227"},
    {"21c0b1a1c0c2eab11a722f618343e9db", "3294d2ee186d6fedf65089d86b78b302", "1e8f2ad78e8a5d82d80d0f82bcfae5cf", "e2bb98d17af85162fef6dcdbec612d11",
     "224d0c06603f0018052fa9e634fafde1", "66492256d7c08ca02bbbf74b3faae62c", "56fb99ecd4f79c9224e79e9a6cb258f4", "51a35fc1c5b62c6d6f7acb326c75d44a"},
};
}

[[gnu::always_inline]] inline void axpy_kernel(float a, const float* x, float* y, int n) {
    for (int i = 0; i < n; i++) y[i] += a * x[i];
}

void axpy_generic(float a, const float* x, float* y, int n) { axpy_kernel(a, x, y, n); }

// Apple's clang does not provide the runtime CPU-dispatch symbols the x86
// AVX2 probe references when linking static code into an iOS simulator binary.
#if (defined(__x86_64__) || defined(__i386__)) && !defined(__APPLE__)
[[gnu::target("avx2")]] void axpy_avx2(float a, const float* x, float* y, int n) { axpy_kernel(a, x, y, n); }

bool cpu_has_avx2() {
    __builtin_cpu_init();
    return __builtin_cpu_supports("avx2");
}

void (*const axpy)(float, const float*, float*, int) = cpu_has_avx2() ? axpy_avx2 : axpy_generic;
#else
void (*const axpy)(float, const float*, float*, int) = axpy_generic;
#endif

// y[rows][n] (+)= w[rows][cols] * x[cols][n], x rows `stride` apart.
void gemm(const float* w, int rows, int cols, const float* x, int stride, float* y, int n, bool accumulate) {
    for (int o = 0; o < rows; o++) {
        float* out = y + static_cast<size_t>(o) * n;
        if (!accumulate) std::fill_n(out, n, 0.f);
        for (int i = 0; i < cols; i++) axpy(w[o * cols + i], x + static_cast<size_t>(i) * stride, out, n);
    }
}

void add_bias(float* x, std::span<const float> bias, int width) {
    for (size_t c = 0; c < bias.size(); c++)
        for (int j = 0; j < width; j++) x[c * width + j] += bias[c];
}

void normalize(float* x, int width, std::span<const float> weight, std::span<const float> bias) {
    int n = Ch * width;
    double sum = 0, squares = 0;
    for (int i = 0; i < n; i++) {
        sum += x[i];
        squares += static_cast<double>(x[i]) * x[i];
    }
    float mean = static_cast<float>(sum / n);
    float variance = std::max(static_cast<float>(squares / n - static_cast<double>(mean) * mean), 0.f);
    float inverse = static_cast<float>(1.0 / std::sqrt(variance + LnEps));
    for (int c = 0; c < Ch; c++) {
        float gain = inverse * weight[c], offset = bias[c] - mean * gain;
        for (int j = 0; j < width; j++) x[c * width + j] = x[c * width + j] * gain + offset;
    }
}

float gelu(float x) { return 0.5f * x * (1.f + std::tanh(0.7978845608f * (x + 0.044715f * x * x * x))); }

// Frequency-kernel convolutions are stored tap-major so each tap is one matrix product.
std::vector<float> tap_major(std::span<const float> w) {
    std::vector<float> result(w.size());
    for (int o = 0; o < Ch; o++)
        for (int i = 0; i < Ch; i++)
            for (int k = 0; k < 3; k++) result[(k * Ch + o) * Ch + i] = w[(o * Ch + i) * 3 + k];
    return result;
}

class Mt19937 {
public:
    explicit Mt19937(uint32_t seed) {
        state_[0] = seed;
        for (uint32_t i = 1; i < 624; i++) state_[i] = 1812433253u * (state_[i - 1] ^ (state_[i - 1] >> 30)) + i;
    }

    uint32_t next() {
        if (index_ == 624) {
            for (int i = 0; i < 624; i++) {
                uint32_t y = (state_[i] & 0x80000000u) | (state_[(i + 1) % 624] & 0x7fffffffu);
                state_[i] = state_[(i + 397) % 624] ^ (y >> 1) ^ ((y & 1) ? 0x9908b0dfu : 0);
            }
            index_ = 0;
        }
        uint32_t x = state_[index_++];
        x ^= x >> 11;
        x ^= (x << 7) & 0x9d2c5680u;
        x ^= (x << 15) & 0xefc60000u;
        return x ^ (x >> 18);
    }

    float unit() { return static_cast<float>(next() >> 8) * 5.9604645e-08f; }

private:
    std::array<uint32_t, 624> state_;
    int index_ = 624;
};

}

struct Vocoder::Weights {
    struct Block {
        std::vector<float> scale, depthwise, norm_weight, norm_bias, expand, expand_bias, reduce, reduce_bias;
    };

    std::unique_ptr<PackedMatrix> projection;
    std::vector<float> projection_bias, stem, stem_norm_weight, stem_norm_bias, final_norm_weight, final_norm_bias;
    std::vector<float> head_a, head_a_bias, head_b, head_b_bias;
    std::array<std::vector<float>, 3> down, down_bias, up, up_bias;
    std::array<Block, Stages * PerStage> blocks;
    std::array<double, Fft> window, synthesis;
    std::array<double, Hop> norm{};
    struct Overlap {
        int source, count, target;
    };
    std::array<Overlap, 4> overlaps;
    double lowpass_b, lowpass_a;
};

namespace {

using Weights = Vocoder::Weights;

class Run {
public:
    Run(const Weights& w, std::span<const float> condition, std::span<const float> hz, std::span<const float> voiced)
        : w_(w), condition_(condition), hz_(hz), voiced_(voiced), calls_(static_cast<int>(hz.size())), fft_(Fft) {
        theta_.resize(static_cast<size_t>(calls_) * Hop);
        plain_.resize(theta_.size());
        noise_.resize(static_cast<size_t>(calls_) * Hop);
        mid_theta_.resize(calls_);
        phase_ = static_cast<float>(static_cast<double>(Mt19937(0xBEEF).next() >> 8) * 5.9604645e-08 * 6.2831855);
        for (int i = 0; i < Stages * PerStage; i++)
            history_[i].assign(static_cast<size_t>(Chunk + Kernel - 1) * frame_size(i), 0.f);
        planes_.resize(static_cast<size_t>(Chunk) * Planes * Bins);
        heads_.resize(static_cast<size_t>(Chunk) * Heads * Wide);
        sides_.resize(Vocoder::Lookahead + Chunk);
    }

    Vocoder::Output run() {
        std::vector<float> output(static_cast<size_t>(calls_) * Hop);
        for (int first = 0; first < calls_; first += Chunk) {
            int count = std::min(Chunk, calls_ - first);
            for (int n = 0; n < count; n++) analyse(first + n, planes_.data() + static_cast<size_t>(n) * Planes * Bins);
            network(count);
            for (int n = 0; n < count; n++)
                resynthesize(first + n, heads_.data() + static_cast<size_t>(n) * Heads * Wide, output.data() + static_cast<size_t>(first + n) * Hop);
        }
        std::fill_n(output.begin(), std::min<size_t>(Vocoder::Latency * Hop, output.size()), 0.f);
        return {std::move(output), std::move(plain_)};
    }

private:
    struct Side {
        std::array<float, Classes * Bins> mask, cos, sin{};
        std::array<float, Bins> noise_re{}, noise_im{};
    };

    static int frame_size(int block) { return Ch * (Widths[block / PerStage] + Kernel - 1); }

    float normal() {
        if (has_spare_) {
            has_spare_ = false;
            return spare_;
        }
        while (true) {
            float a = rng_.unit() * 2 - 1, b = rng_.unit() * 2 - 1, s = a * a + b * b;
            if (s >= 1.f || a == 0 || b == 0) continue;
            float m = static_cast<float>(std::sqrt(-2.0 * static_cast<float>(std::log(s)) / s));
            spare_ = m * b;
            has_spare_ = true;
            return m * a;
        }
    }

    void spectrum(const std::array<double, Fft>& segment, float* re, float* im, double scale) {
        std::array<double, Fft> windowed;
        for (int i = 0; i < Fft; i++) windowed[i] = segment[i] * w_.window[i];
        std::array<std::complex<double>, Bins> bins;
        fft_.forward(windowed, bins);
        for (int k = 0; k < Bins; k++) {
            double sign = (k & 1) ? -scale : scale;
            re[k] = static_cast<float>(bins[k].real() * sign);
            im[k] = static_cast<float>(bins[k].imag() * sign);
        }
    }

    void harmonic(int cls, double f0, int start, int total, double gate, float* re, float* im) {
        int first = cls < Classes - 1 ? cls + 1 : Classes, centre = start + Fft / 2;
        double reference = centre >= 0 && centre < total ? theta_[centre] : 0;
        double fm = std::max(f0, 1e-5), top = std::floor(Rate * 0.5 / fm);
        double amplitude = std::sqrt(2.0 / std::max(top, 1.0)) * 0.1 * (f0 > 0 ? 1 : 0), count = std::floor((top - first) / Classes) + 1;
        std::array<double, Fft> raw{};
        if (count > 0) {
            for (int i = 0; i < Fft; i++) {
                if (start + i < 0 || start + i >= total) continue;
                double d = theta_[start + i] - reference, denominator = std::sin(2 * d);
                raw[i] = amplitude * (std::abs(denominator) <= 1e-6 ? std::sin(d * first) * count
                                                                  : std::sin(((count - 1) * 2 + first) * d) * std::sin(2 * d * count) / denominator);
            }
        }
        double x1 = 0, y1 = 0;
        for (int i = 0; i < Fft; i++) {
            y1 = (raw[i] + x1) * w_.lowpass_b + y1 * w_.lowpass_a;
            x1 = raw[i];
            raw[i] = y1;
        }
        spectrum(raw, re, im, gate);
    }

    void classify(double f0, double centre_phase, Side& side) {
        double fm = std::max(f0, 1e-5);
        std::array<double, Classes> distance;
        for (int k = 0; k < Bins; k++) {
            double position = k * (Rate / static_cast<double>(Fft)) / fm;
            for (int j = 0; j < Classes; j++) {
                int first = j < Classes - 1 ? j + 1 : Classes;
                double h = std::max(std::round((position - first) / Classes) * Classes + first, static_cast<double>(first));
                distance[j] = std::abs(position - h) * fm;
                double phi = 0;
                if (f0 > 0) {
                    phi = std::fmod(centre_phase * h - M_PI / 2, 2 * M_PI);
                    if (phi < 0) phi += 2 * M_PI;
                }
                side.mask[j * Bins + k] = 1;
                side.cos[j * Bins + k] = static_cast<float>(std::cos(phi));
                side.sin[j * Bins + k] = static_cast<float>(std::sin(phi));
            }
            if (f0 <= 0) continue;
            for (int j = 0; j < Classes; j++) {
                double others = std::numeric_limits<double>::max();
                for (int i = 0; i < Classes; i++)
                    if (i != j) others = std::min(others, distance[i]);
                side.mask[j * Bins + k] = ThresholdHz < distance[j] ? (distance[j] <= others ? 1.f : 0.f) : 1.f;
            }
        }
    }

    void analyse(int m, float* planes) {
        const float two_pi = 6.2831855f;
        float f0 = hz_[m], slope = (f0 - last_hz_) / Hop, phase = phase_, plain = plain_phase_;
        for (int i = 0; i < Hop; i++) {
            float advance = ((i * slope + last_hz_) * two_pi) / Rate;
            phase += advance;
            plain += advance;
            theta_[static_cast<size_t>(m) * Hop + i] = std::fmod(phase, two_pi);
            plain_[static_cast<size_t>(m) * Hop + i] = std::fmod(plain, two_pi);
        }
        phase_ = theta_[static_cast<size_t>(m) * Hop + Hop - 1];
        plain_phase_ = plain_[static_cast<size_t>(m) * Hop + Hop - 1];
        last_hz_ = f0;
        mid_theta_[m] = theta_[static_cast<size_t>(m) * Hop + Hop / 2];
        double delayed_hz = m >= AnalysisDelay ? hz_[m - AnalysisDelay] : 0;
        double centre_phase = m >= AnalysisDelay - 1 ? mid_theta_[m - AnalysisDelay + 1] : 0;
        double gate = 0;
        for (int i = m - 7; i < m - 2; i++) gate += i >= 0 ? voiced_[i] : 0;
        gate = gate / 5 * (1 - GateFloor) + GateFloor;
        int total = (m + 1) * Hop;
        for (int c = 0; c < Classes; c++)
            harmonic(c, delayed_hz, (m - AnalysisDelay + 1) * Hop - (Fft - Hop) / 2, total, gate, planes + 2 * c * Bins, planes + (2 * c + 1) * Bins);

        for (int i = 0; i < Hop; i++) noise_[static_cast<size_t>(m) * Hop + i] = normal();
        std::array<double, Fft> segment{};
        int start = (m - AnalysisDelay) * Hop - (Fft - Hop) / 2;
        for (int i = 0; i < Fft; i++)
            if (start + i >= 0 && start + i < total) segment[i] = noise_[start + i];
        Side& side = sides_[m % sides_.size()];
        spectrum(segment, side.noise_re.data(), side.noise_im.data(), NoiseScale);
        classify(delayed_hz, centre_phase, side);
        for (int k = 0; k < Bins; k++) {
            float re = 0, im = 0;
            for (int j = 0; j < Classes; j++) {
                float mask = side.mask[j * Bins + k], c = side.cos[j * Bins + k], s = side.sin[j * Bins + k];
                re += mask * (side.noise_re[k] * c + side.noise_im[k] * s);
                im += mask * (side.noise_im[k] * c - side.noise_re[k] * s);
            }
            planes[8 * Bins + k] = re;
            planes[9 * Bins + k] = im;
        }

        float* projected = planes + 10 * Bins;
        std::copy(w_.projection_bias.begin(), w_.projection_bias.end(), projected);
        if (m >= AnalysisDelay)
            w_.projection->mul_add(condition_.subspan(static_cast<size_t>(m - AnalysisDelay) * Vocoder::Condition, Vocoder::Condition), {projected, Bins});
        for (int k = 0; k < Bins; k++) projected[k] = std::tanh(projected[k]);
    }

    static void down(const std::vector<float>& weight, const std::vector<float>& bias, const float* x, int width, float* out, float* gather) {
        int half = width / 2;
        for (int k = 0; k < 3; k++) {
            for (int i = 0; i < Ch; i++)
                for (int j = 0; j < half; j++) {
                    int p = 2 * j + k - 1;
                    gather[i * half + j] = p < 0 || p >= width ? 0 : x[i * width + p];
                }
            gemm(weight.data() + static_cast<size_t>(k) * Ch * Ch, Ch, Ch, gather, half, out, half, k > 0);
        }
        add_bias(out, bias, half);
    }

    static void up(const std::vector<float>& weight, const std::vector<float>& bias, const float* x, int width, float* out, float* padded) {
        int wide = 2 * width, stride = wide + 2;
        std::fill_n(padded, static_cast<size_t>(Ch) * stride, 0.f);
        for (int c = 0; c < Ch; c++)
            for (int j = 0; j < width; j++) {
                float a = x[c * width + j], before = x[c * width + std::max(j - 1, 0)], after = x[c * width + std::min(j + 1, width - 1)];
                padded[c * stride + 1 + 2 * j] = 0.75f * a + 0.25f * before;
                padded[c * stride + 2 + 2 * j] = 0.75f * a + 0.25f * after;
            }
        for (int k = 0; k < 3; k++) gemm(weight.data() + static_cast<size_t>(k) * Ch * Ch, Ch, Ch, padded + k, stride, out, wide, k > 0);
        add_bias(out, bias, wide);
    }

    // The depthwise kernel is centred in time, so a block answers for the frame `Reach` calls back.
    void block(int id, int count, const std::vector<float>& input, std::vector<float>& output) {
        const auto& b = w_.blocks[id];
        int width = Widths[id / PerStage], padded = width + Kernel - 1, size = Ch * padded;
        auto& history = history_[id];
        parallel_for(count, [&](int begin, int end) {
            for (int n = begin; n < end; n++) {
                float* frame = history.data() + static_cast<size_t>(n + Kernel - 1) * size;
                const float* x = input.data() + static_cast<size_t>(n) * Ch * width;
                for (int c = 0; c < Ch; c++) {
                    float* row = frame + c * padded;
                    for (int t = 0; t < Reach; t++) row[t] = x[c * width + Reach - t];
                    std::copy_n(x + c * width, width, row + Reach);
                    for (int t = 0; t < Reach; t++) row[Reach + width + t] = x[c * width + width - 2 - t];
                }
            }
        });
        output.resize(static_cast<size_t>(count) * Ch * width);
        parallel_for(count, [&](int begin, int end) {
            std::vector<float> spread(static_cast<size_t>(Ch) * width), hidden(static_cast<size_t>(Hidden) * width);
            for (int n = begin; n < end; n++) {
                std::fill(spread.begin(), spread.end(), 0.f);
                for (int c = 0; c < Ch; c++)
                    for (int kt = 0; kt < Kernel; kt++) {
                        const float* row = history.data() + static_cast<size_t>(n + kt) * size + c * padded;
                        for (int kf = 0; kf < Kernel; kf++) axpy(b.depthwise[c * Kernel * Kernel + kf * Kernel + kt], row + kf, spread.data() + c * width, width);
                    }
                normalize(spread.data(), width, b.norm_weight, b.norm_bias);
                gemm(b.expand.data(), Hidden, Ch, spread.data(), width, hidden.data(), width, false);
                for (int o = 0; o < Hidden; o++)
                    for (int j = 0; j < width; j++) hidden[o * width + j] = gelu(hidden[o * width + j] + b.expand_bias[o]);
                float* y = output.data() + static_cast<size_t>(n) * Ch * width;
                gemm(b.reduce.data(), Ch, Hidden, hidden.data(), width, y, width, false);
                const float* residual = history.data() + static_cast<size_t>(n + Kernel - 1 - Reach) * size;
                for (int c = 0; c < Ch; c++)
                    for (int j = 0; j < width; j++)
                        y[c * width + j] = (y[c * width + j] + b.reduce_bias[c]) * b.scale[c] + residual[c * padded + Reach + j];
            }
        });
        std::copy_n(history.begin() + static_cast<size_t>(count) * size, static_cast<size_t>(Kernel - 1) * size, history.begin());
    }

    void network(int count) {
        std::vector<float> x(static_cast<size_t>(count) * Ch * Widths[Stages - 1]);
        parallel_for(count, [&](int begin, int end) {
            std::vector<float> stem(Ch * Bins), level(Ch * Wide), next(Ch * Wide), scratch(Ch * Wide);
            for (int n = begin; n < end; n++) {
                gemm(w_.stem.data(), Ch, Planes, planes_.data() + static_cast<size_t>(n) * Planes * Bins, Bins, stem.data(), Bins, false);
                normalize(stem.data(), Bins, w_.stem_norm_weight, w_.stem_norm_bias);
                for (int c = 0; c < Ch; c++) {
                    std::copy_n(stem.data() + c * Bins, Bins, level.data() + c * Wide);
                    for (int t = 0; t < Wide - Bins; t++) level[c * Wide + Bins + t] = stem[c * Bins + 511 - t];
                }
                for (int s = 0; s < Stages - 1; s++) {
                    float* out = s == Stages - 2 ? x.data() + static_cast<size_t>(n) * Ch * Widths[Stages - 1] : next.data();
                    down(w_.down[s], w_.down_bias[s], level.data(), Widths[s], out, scratch.data());
                    level.swap(next);
                }
            }
        });
        std::vector<float> y;
        for (int s = Stages - 1; s >= 0; s--) {
            if (s < Stages - 1) {
                int narrow = Widths[s + 1];
                y.resize(static_cast<size_t>(count) * Ch * Widths[s]);
                parallel_for(count, [&](int begin, int end) {
                    std::vector<float> padded(static_cast<size_t>(Ch) * (2 * narrow + 2));
                    for (int n = begin; n < end; n++)
                        up(w_.up[Stages - 2 - s], w_.up_bias[Stages - 2 - s], x.data() + static_cast<size_t>(n) * Ch * narrow, narrow,
                           y.data() + static_cast<size_t>(n) * Ch * Widths[s], padded.data());
                });
                x.swap(y);
            }
            for (int j = 0; j < PerStage; j++) {
                block(s * PerStage + j, count, x, y);
                x.swap(y);
            }
        }
        parallel_for(count, [&](int begin, int end) {
            for (int n = begin; n < end; n++) {
                float* frame = x.data() + static_cast<size_t>(n) * Ch * Wide;
                float* heads = heads_.data() + static_cast<size_t>(n) * Heads * Wide;
                normalize(frame, Wide, w_.final_norm_weight, w_.final_norm_bias);
                gemm(w_.head_a.data(), 8, Ch, frame, Wide, heads, Wide, false);
                gemm(w_.head_b.data(), 2, Ch, frame, Wide, heads + 8 * Wide, Wide, false);
                add_bias(heads, w_.head_a_bias, Wide);
                add_bias(heads + 8 * Wide, w_.head_b_bias, Wide);
            }
        });
    }

    void resynthesize(int m, const float* heads, float* out) {
        static const Side Idle = [] {
            Side side;
            side.mask.fill(1.f);
            side.cos.fill(1.f);
            return side;
        }();
        const Side& side = m >= Vocoder::Lookahead ? sides_[(m - Vocoder::Lookahead) % sides_.size()] : Idle;
        std::array<std::complex<double>, Bins> bins;
        for (int k = 0; k < Bins; k++) {
            float b0 = heads[8 * Wide + k], b1 = heads[9 * Wide + k];
            float re = b0 * side.noise_re[k] - b1 * side.noise_im[k], im = b1 * side.noise_re[k] + b0 * side.noise_im[k];
            for (int j = 0; j < Classes; j++) {
                float mask = side.mask[j * Bins + k], c = side.cos[j * Bins + k], s = side.sin[j * Bins + k];
                float a = heads[2 * j * Wide + k] * mask, b = heads[(2 * j + 1) * Wide + k] * mask;
                re += a * c - b * s;
                im += b * c + a * s;
            }
            double sign = (k & 1) ? -1 : 1;
            bins[k] = {re * sign, k == 0 || k == Bins - 1 ? 0 : im * sign};
        }
        auto& frame = frames_[m & 3];
        fft_.inverse(bins, frame);
        for (int i = 0; i < Fft; i++) frame[i] *= w_.synthesis[i];
        std::array<double, Hop> sum{};
        for (int u = 0; u < 4 && m - u >= 0; u++) {
            auto [source, count, target] = w_.overlaps[u];
            const auto& f = frames_[(m - u) & 3];
            for (int i = 0; i < count; i++) sum[target + i] += f[source + i];
        }
        for (int i = 0; i < Hop; i++) out[i] = static_cast<float>(sum[i] * w_.norm[i]);
    }

    const Weights& w_;
    std::span<const float> condition_, hz_, voiced_;
    int calls_;
    RealFourierTransform fft_;
    Mt19937 rng_{12345};
    std::vector<float> theta_, plain_, noise_, mid_theta_, planes_, heads_;
    std::array<std::vector<float>, Stages * PerStage> history_;
    std::vector<Side> sides_;
    std::array<std::array<double, Fft>, 4> frames_{};
    float phase_, plain_phase_ = 0, last_hz_ = 0, spare_ = 0;
    bool has_spare_ = false;
};

}

Vocoder::Vocoder(json::Value timbre) : w_(std::make_unique<Weights>()) {
    auto section = timbre.get_property(key::Core).get_property(key::Section);
    if (section.get_property(key::Config).get_property(key::CausalBlocks).get_boolean())
        throw InvalidDataError("This timbre model uses the causal vocoder layout, which VOCALOID7 voices do not.");
    auto tensors = section.get_property(key::Tensors);
    auto tensor = [&](std::string_view name) { return ModelFile::floats(tensors.get_property(name).get_property(key::TensorData)); };

    auto projection = tensor(key::ProjectionWeight);
    for (float& v : projection) v = half_to_float(float_to_half(v));
    w_->projection = std::make_unique<PackedMatrix>(projection, Bins, Condition);
    w_->projection_bias = tensor(key::ProjectionBias);
    w_->stem = tensor(key::StemWeight);
    w_->stem_norm_weight = tensor(key::StemNormWeight);
    w_->stem_norm_bias = tensor(key::StemNormBias);
    for (int i = 0; i < 3; i++) {
        w_->down[i] = tap_major(tensor(key::Down[i][0]));
        w_->down_bias[i] = tensor(key::Down[i][1]);
        w_->up[i] = tap_major(tensor(key::Up[i][0]));
        w_->up_bias[i] = tensor(key::Up[i][1]);
    }
    for (int i = 0; i < Stages * PerStage; i++) {
        const auto& names = key::Blocks[i];
        w_->blocks[i] = {tensor(names[0]), tensor(names[1]), tensor(names[2]), tensor(names[3]),
                         tensor(names[4]), tensor(names[5]), tensor(names[6]), tensor(names[7])};
    }
    w_->final_norm_weight = tensor(key::FinalNormWeight);
    w_->final_norm_bias = tensor(key::FinalNormBias);
    w_->head_a = tensor(key::HeadAWeight);
    w_->head_a_bias = tensor(key::HeadABias);
    w_->head_b = tensor(key::HeadBWeight);
    w_->head_b_bias = tensor(key::HeadBBias);

    std::array<double, Fft> hann;
    for (int i = 0; i < Fft; i++) {
        int j = i - 32;
        double x = 2 * M_PI * j / 960;
        w_->window[i] = j < 0 || j >= 960 ? 0 : 0.35875 - 0.48829 * std::cos(x) + 0.14128 * std::cos(2 * x) - 0.01168 * std::cos(3 * x);
        double v = (i - Fft * 0.5) / Hop;
        hann[i] = std::abs(v) >= 1 ? 0 : (std::cos(v * M_PI) + 1) * 0.5;
        w_->synthesis[i] = hann[i] / std::max(w_->window[i], 1e-3);
    }
    for (int u = 0; u < 4; u++) {
        int a = std::max(std::min((u - 2) * Hop, Fft / 2) + Fft / 2, 0), b = std::max(std::min((u - 1) * Hop, Fft / 2) + Fft / 2, 0);
        w_->overlaps[u] = {a, b - a, b <= Hop ? Hop - b : 0};
        for (int i = 0; i < b - a; i++) w_->norm[w_->overlaps[u].target + i] += hann[a + i];
    }
    for (double& v : w_->norm) v = 1.0 / std::max(v, 1e-8);
    double t = std::tan(LowpassHz * M_PI / Rate), denominator = 1.0 / t + 1.0;
    w_->lowpass_b = 1.0 / denominator;
    w_->lowpass_a = -((1.0 - 1.0 / t) / denominator);
}

Vocoder::~Vocoder() = default;

Vocoder::Output Vocoder::synthesize(std::span<const float> condition, std::span<const float> hz, std::span<const float> voiced) const {
    return Run(*w_, condition, hz, voiced).run();
}

}
