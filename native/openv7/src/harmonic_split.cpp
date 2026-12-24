#include "openv7/harmonic_split.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <cfloat>
#include <cmath>
#include <complex>
#include <cstdint>
#include <optional>
#include <vector>

#include "openv7/fft.hpp"

namespace openv7 {

namespace {

using Complex = std::complex<float>;

constexpr int N = HarmonicSplit::Block, Rate = 32000, MaxHarmonics = 512, MaxFft = 4096, Tail = HarmonicSplit::Delay - N;
constexpr float TwoPi = 6.2831855f, Pi = 3.1415927f, MinHz = 40.f, CrossfadeMs = 20.f;
const float WindowTerms[4] = {std::bit_cast<float>(0x3eba2768u), std::bit_cast<float>(0x3efa7579u), std::bit_cast<float>(0x3e0be0bdu),
                              std::bit_cast<float>(0x3c2e5802u)};

// The engine rounds through a double with the default rounding mode, and floors by rounding x - 0.5 the same way.
int round_even(float x) { return static_cast<int>(std::nearbyint(static_cast<double>(x))); }
int floor_wide(float x) { return static_cast<int>(std::nearbyint(static_cast<double>(x) - 0.499999999985)); }

float smooth(float t) { return (3.f - (t + t)) * t * t; }

struct Ring {
    explicit Ring(int size, float fill = 0) : data(size, fill), mask(size - 1) {}

    void push(float v) { data[pos++ & mask] = v; }
    float at(int64_t i) const { return data[i & mask]; }

    std::vector<float> data;
    int64_t mask, pos = 0;
};

struct Harmonic {
    float db, phase;
};

struct Targets {
    std::vector<float> db;
    std::vector<int> map;
    float hz;
};

float dirichlet(float w, float n) {
    float s = std::sin(w * 0.5f), a = n * 0.5f * w, denominator = s * n;
    if (std::abs(denominator) > 1e-7f) return std::sin(a) / denominator;
    if (std::abs(a) > 0.0025f) return std::sin(a) / a;
    float a2 = a * a;
    return ((1.f - a2 * 0.16666667f) + a2 * a2 * 0.008333334f) - a2 * a2 * a2 * 0.0001984127f;
}

}

struct HarmonicSplit::State {
    State() {
        for (int i = 0; i < 1024; i++) {
            float w = WindowTerms[0];
            for (int k = 1; k < 4; k++) w = w + std::cos(static_cast<float>(k) * TwoPi * static_cast<float>(i) * 0.00048875855f) * WindowTerms[k];
            window[i] = w;
            float x = (static_cast<float>(i) * (4.f / 1023.f) * TwoPi) / 4096.f, sum = 0;
            for (int k = 0; k < 4; k++) {
                float d = static_cast<float>(k) * TwoPi * (1.f / 4096.f);
                sum = sum + (dirichlet(x - d, 4096.f) + dirichlet(d + x, 4096.f)) * WindowTerms[k];
            }
            lobe[i] = sum / (WindowTerms[0] + WindowTerms[0]);
        }
        for (int j = 0; j < 2 * N; j++) {
            hann[j] = 0.5f - std::cos(static_cast<float>(j) * TwoPi / static_cast<float>(2 * N)) * 0.5f;
            sine[j] = std::sin((static_cast<float>(j) + 0.5f) * Pi / static_cast<float>(2 * N));
        }
        uint32_t seed = 123456789;
        for (uint32_t& word : rng) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            word = seed;
        }
    }

    double window_at(float position) const {
        double x = std::abs(static_cast<double>(position)) * 2046.0;
        int i = static_cast<int>(std::nearbyint(x - 0.499999999985));
        return i < 1024 ? (window[i + 1] - window[i]) * (x - i) + window[i] : 0.0;
    }

    float lobe_at(float x) const {
        int i = floor_wide(x);
        return i < 1024 ? (x - static_cast<float>(i)) * (lobe[i + 1] - lobe[i]) + lobe[i] : 0.f;
    }

    uint32_t random() {
        uint32_t t = rng[0] ^ (rng[0] << 11);
        rng[0] = rng[1];
        rng[1] = rng[2];
        rng[2] = rng[3];
        return rng[3] = (((rng[3] >> 11) ^ t) >> 8) ^ rng[3] ^ t;
    }

    RealFourierTransform& fft(int size) { return size == 1024 ? fft1024 : size == 2048 ? fft2048 : fft4096; }

    std::vector<Complex> forward(std::span<const double> samples, int size) {
        std::vector<std::complex<double>> bins(size / 2 + 1);
        fft(size).forward(samples, bins);
        return {bins.begin(), bins.end()};
    }

    // The time signal comes back centred: sample `i` of the block around the analysis point is `signal[(i - N) mod size]`.
    std::vector<double> to_signal(std::span<const Complex> bins, int size) {
        std::vector<std::complex<double>> wide(bins.begin(), bins.end());
        std::vector<double> samples(size);
        fft(size).inverse(wide, samples);
        return samples;
    }

    float harmonic_db(int k) const { return k == 0 ? harmonics[1].db - 3.f : harmonics[k].db; }

    int find_harmonics(std::span<const Complex> spectrum, int size, float f0);
    std::vector<float> envelope(int bins, int size, float f0, int count) const;
    Targets targets(float target_hz, float f0, std::span<const float> envelope, int size, int count, float warp, std::optional<std::vector<int>>& previous) const;
    std::vector<Complex> harmonic_spectrum(int size, int length, float f0, int count) const;
    std::vector<Complex> move_lobes(std::span<const Complex> spectrum, float f0, float source_offset, int count, const Targets& targets, float target_offset) const;
    std::vector<float> render(std::span<const Complex> spectrum, int size, int length, float f0, float source_offset, int count, const Targets& targets,
                              float target_offset);
    std::vector<double> breath_noise(std::span<const Complex> residual, int size, int length, float f0, int count, float amount, float& residual_gain);
    std::array<float, 2 * N> crossfade(int64_t centre, bool& need_shifted, bool& need_plain) const;

    Ring wave{8192}, phase{4096}, shifted_phase{4096}, hz{4096}, target_hz{4096}, warp{4096}, breath{4096}, voiced{8192, 1.f};
    float previous_phase = 0, accumulated = 0;
    std::array<double, 1025> window{};
    std::array<float, 1025> lobe{};
    std::array<float, 2 * N> hann, sine, previous_harmonic{}, previous_aperiodic{};
    std::array<Harmonic, MaxHarmonics> harmonics{};
    std::array<float, MaxFft / 2 + 2> level{};
    std::optional<std::vector<int>> shifted_map, plain_map;
    std::array<uint32_t, 4> rng;
    RealFourierTransform fft1024{1024}, fft2048{2048}, fft4096{4096};
};

int HarmonicSplit::State::find_harmonics(std::span<const Complex> spectrum, int size, float f0) {
    const int bins = size / 2 + 1;
    const float rate = Rate, width = static_cast<float>(size), inverse_rate = static_cast<float>(1.0 / Rate);
    const float quarter = f0 * 0.25f, half = f0 * 0.5f, three_quarters = f0 * 0.75f;
    std::vector<float> score(bins + 1);
    for (int k = 0; k <= bins; k++) {
        float frequency = (static_cast<float>(k) * rate) / width;
        float x = frequency - static_cast<float>(round_even(frequency / f0 - 0.49999997f)) * f0, bias = 0;
        if (x >= quarter && x < half) bias = ((x - quarter) * -24.f) / quarter;
        else if (x >= half && x < three_quarters) bias = ((1.f - (x - half)) * -24.f) / quarter - 24.f;
        score[k] = bias + level[k];
    }
    auto peak = [&](int a, int b) { return b < a ? a : static_cast<int>(std::max_element(score.begin() + a, score.begin() + b + 1) - score.begin()); };
    auto angle = [&](int k) { return std::atan2(spectrum[k].imag(), spectrum[k].real()); };

    int half_step = round_even(width * 0.5f * f0 * inverse_rate);
    harmonics[0] = {level[peak(0, half_step)], 0.f};
    int count = 1, end = half_step;
    for (int centre = round_even(width * f0 * inverse_rate); centre < bins && count < MaxHarmonics - 1;
         centre = round_even(static_cast<float>(count) * f0 * width * inverse_rate)) {
        int start = end + 1;
        end = std::min(half_step + centre, size / 2 - 1);
        int p = peak(start, end);
        float a = level[p - 1], b = level[p], c = level[p + 1];
        if (b <= a || b <= c) {
            harmonics[count++] = {b, angle(p)};
            continue;
        }
        float u = (c - a) * 0.5f, v = (c + a) * 0.5f - b, offset = -u / (v + v), p0, p1;
        if (offset >= 0) {
            p0 = angle(p);
            p1 = angle(p + 1);
        } else {
            p0 = angle(p - 1);
            p1 = angle(p);
            offset = offset + 1.f;
        }
        float step = p1 - p0;
        step = step - static_cast<float>(round_even((step * 0.15915494f + 0.5f) - 0.49999997f)) * TwoPi;
        harmonics[count++] = {b - (u * u) / (v * 4.f), step * offset + p0};
    }
    return count;
}

std::vector<float> HarmonicSplit::State::envelope(int bins, int size, float f0, int count) const {
    const float rate = Rate, bin_hz = rate / static_cast<float>(size), octaves = std::log2((rate * 0.5f) / f0);
    const int last = count - 1;
    auto position = [&](int k) { return static_cast<float>(k) * bin_hz * (1.f / f0); };
    auto linear = [&](int k) {
        float x = position(k);
        if (!(x < static_cast<float>(last))) return harmonics[last].db;
        int j = static_cast<int>(x);
        float low = harmonic_db(j);
        return (harmonics[j + 1].db - low) * (x - static_cast<float>(j)) + low;
    };
    auto spline = [&](int k) {
        float x = position(k);
        if (!(x < static_cast<float>(last))) return harmonics[last].db;
        int j = floor_wide(x);
        float t = x - static_cast<float>(j), y0 = harmonic_db(j), y1 = harmonic_db(j + 1);
        float m0 = j == 0 ? 0.f : y1 - harmonic_db(std::max(j - 1, 0)), m1 = j + 1 == last ? 0.f : harmonic_db(std::min(j + 2, last)) - y0;
        float t2 = t * t, h = ((t + t) - 3.f) * t2 + 1.f;
        return ((t - 2.f) * t2 + t) * m0 + h * y0 + (1.f - h) * y1 + (t - 1.f) * t2 * m1;
    };
    std::vector<float> result(bins);
    if (count >= 5) {
        for (int k = 0; k < bins; k++) result[k] = spline(k);
    } else if (count == 4) {
        float l3 = std::log2(3.f), w = std::clamp((octaves - l3) / (2.f - l3), 0.f, 1.f);
        for (int k = 0; k < bins; k++) result[k] = (1.f - w) * linear(k) + w * spline(k);
    } else if (count == 3) {
        for (int k = 0; k < bins; k++) result[k] = linear(k);
    } else if (count == 2) {
        float top = harmonics[1].db, low = top - 3.f, w = std::clamp(octaves, 0.f, 1.f);
        for (int k = 0; k < bins; k++) {
            float x = position(k);
            result[k] = (1.f - w) * top + w * (x >= 1.f ? top : (top - low) * x + low);
        }
    } else {
        float w = std::clamp(octaves + 1.f, 0.f, 1.f);
        std::fill(result.begin(), result.end(), w * harmonics[0].db - (1.f - w) * 100.f);
    }
    return result;
}

namespace {

float warped_hz(float w, float alpha) {
    float a = std::atan2(std::sin(w) * -alpha, 1.f - std::cos(w) * -alpha);
    return std::max(((a + a + w) * static_cast<float>(Rate)) / TwoPi, 0.f);
}

}

Targets HarmonicSplit::State::targets(float target_hz, float f0, std::span<const float> envelope, int size, int count, float warp,
                                      std::optional<std::vector<int>>& previous) const {
    const float rate = Rate;
    const int bins = size / 2 + 1, n = std::min(1 - static_cast<int>((rate * -0.5f) / target_hz), MaxHarmonics);
    Targets result{std::vector<float>(n), std::vector<int>(n), target_hz};
    result.db[0] = harmonics[0].db;
    float octave_gain = std::log(std::max(target_hz / f0, FLT_MIN)) * 1.442695f * 6.0206f;
    for (int i = 1; i < n; i++) {
        float position = (warped_hz((static_cast<float>(i) * target_hz * TwoPi) / rate, warp) * static_cast<float>(size)) / rate;
        int k = static_cast<int>(position);
        float db = k < bins - 2 ? (envelope[k + 1] - envelope[k]) * (position - static_cast<float>(k)) + envelope[k] : envelope[bins - 1];
        result.db[i] = db + octave_gain;
    }
    for (int i = 1; i < n; i++) {
        float hz = static_cast<float>(i) * target_hz;
        int j = 1;
        bool keep = false;
        if (previous && static_cast<int>(previous->size()) >= i + 1) {
            j = (*previous)[i];
            keep = !(18.f <= (result.db[i] - harmonics[j].db) - octave_gain) && !(f0 * 3.f <= std::abs(hz - static_cast<float>(j) * f0));
        }
        if (!keep) {
            j = 1;
            if (f0 < hz) {
                float ratio = hz / f0;
                int low = std::min(round_even(ratio - 0.49999997f), count - 1), high = std::min(low + 1, count - 1);
                j = std::min(round_even(ratio), count - 1);
                if (3.f <= (result.db[i] - harmonics[j].db) - octave_gain) j = harmonics[high].db <= harmonics[low].db ? low : high;
            }
        }
        result.map[i] = j;
    }
    previous = result.map;
    if (warp != 0) {
        for (int i = 1; i < n; i++) {
            if (result.map[i] <= 0) continue;
            float x = (static_cast<float>(result.map[i]) * f0 * TwoPi) / rate;
            result.map[i] = std::max(std::min(static_cast<int>(warped_hz(x, warp) / f0 + 0.5f), count - 1), 1);
        }
    }
    return result;
}

std::vector<Complex> HarmonicSplit::State::harmonic_spectrum(int size, int length, float f0, int count) const {
    const int half = size / 2;
    std::vector<Complex> result(half + 1);
    const float ratio = static_cast<float>(size) / static_cast<float>(length), reach = 4.f * ratio, inverse = 1.f / ratio;
    for (int h = 1; h < count; h++) {
        float position = std::abs((static_cast<float>(size) * (static_cast<float>(h) * f0)) / static_cast<float>(Rate));
        int low = std::max(round_even((position - reach) + 0.49999997f), -half), high = std::min(round_even((reach + position) - 0.49999997f), size);
        float amplitude = std::pow(10.f, (harmonics[h].db + 6.0206f) * 0.05f), angle = harmonics[h].phase;
        Complex z(std::cos(angle) * amplitude * 0.5f, std::sin(angle) * amplitude * 0.5f);
        auto weight = [&](int k) { return lobe_at(std::abs((position - static_cast<float>(k)) * inverse) * (1023.f / 4.f)); };
        for (int k = low; k <= 0; k++) result[-k] += std::conj(z) * weight(k);
        for (int k = std::max(low - 4, 0); k <= std::min(high, half); k++) result[k] += z * weight(k);
        for (int k = half; k <= high; k++) result[2 * half - k] += std::conj(z) * weight(k);
    }
    return result;
}

// Copies the neighbourhood of each mapped source harmonic to its target harmonic, with the target's gain and phase.
std::vector<Complex> HarmonicSplit::State::move_lobes(std::span<const Complex> spectrum, float f0, float source_offset, int count, const Targets& targets,
                                                      float target_offset) const {
    const int bins = static_cast<int>(spectrum.size()), two = 2 * bins, size = two - 2;
    const float rate = Rate, reach = (static_cast<float>(size) * 0.5f * f0) / rate;
    std::vector<Complex> result(bins);
    for (size_t i = 0; i < targets.map.size(); i++) {
        int j = targets.map[i];
        float gain = std::pow(10.f, (targets.db[i] - harmonics[j].db) * 0.05f);
        float angle = static_cast<float>(j) * TwoPi * f0 * source_offset - static_cast<float>(i) * TwoPi * targets.hz * target_offset;
        Complex z(std::cos(angle) * gain, std::sin(angle) * gain);
        float target = (static_cast<float>(static_cast<int>(i) * size) * targets.hz) / rate, source = (static_cast<float>(j * size) * f0) / rate;
        int low = round_even((target - reach) + 0.49999997f), high = round_even(target + reach + 0.49999997f);
        auto sample = [&](int k) {
            float x = (static_cast<float>(k) + source) - target;
            int n = round_even(x - 0.49999997f);
            float t = x - static_cast<float>(n);
            auto tap = [&](int index) { return spectrum[index < 0 ? -index : index >= bins ? two - index - 2 : index]; };
            Complex p0 = tap(n - 1), p1 = tap(n), p2 = tap(n + 1), p3 = tap(n + 2);
            return ((((p1 - p2) * 1.5f + (p3 - p0) * 0.5f) * t + (((p0 - p1 * 2.5f) + p2 + p2) - p3 * 0.5f)) * t + (p2 - p0) * 0.5f) * t + p1;
        };
        if (j != 0)
            for (int k = low; k < 0; k++) result[-k] += std::conj(sample(k) * z);
        for (int k = std::min(std::max(low, 0), bins); k < std::min(std::max(high, 0), bins); k++) result[k] += sample(k) * z;
        if (j != count - 1)
            for (int k = bins; k < high; k++) result[two - 2 - k] += std::conj(sample(k) * z);
    }
    return result;
}

std::vector<float> HarmonicSplit::State::render(std::span<const Complex> spectrum, int size, int length, float f0, float source_offset, int count,
                                                const Targets& targets, float target_offset) {
    auto signal = to_signal(move_lobes(spectrum, f0, source_offset, count, targets, target_offset), size);
    std::vector<float> block(2 * N);
    for (int i = 0; i < 2 * N; i++) {
        float w = static_cast<float>(window_at(static_cast<float>(i - N) / static_cast<float>(length)));
        block[i] = (hann[i] / w) * static_cast<float>(signal[(i - N + size) % size]);
    }
    return block;
}

std::vector<double> HarmonicSplit::State::breath_noise(std::span<const Complex> residual, int size, int length, float f0, int count, float amount,
                                                       float& residual_gain) {
    const int bins = size / 2 + 1;
    const float rate = Rate;
    std::vector<float> power(bins), weight(bins, 1.f);
    for (int k = 0; k < bins; k++) power[k] = residual[k].real() * residual[k].real() + residual[k].imag() * residual[k].imag();
    float period = (static_cast<float>(size) / rate) * f0, lobe_width = (4.f * static_cast<float>(size)) / static_cast<float>(length);
    lobe_width = lobe_width + lobe_width;
    float reach = std::min(lobe_width, period * 0.4f), inverse = 1.f / std::max(reach, 1e-06f);
    for (int h = 1; h < count; h++) {
        float centre = static_cast<float>(h) * period;
        int low = std::max(1, static_cast<int>(std::floor(centre - reach))), high = std::min(bins - 2, static_cast<int>(std::ceil(centre + reach)));
        for (int k = low; k <= high; k++) {
            float d = std::abs(static_cast<float>(k) - centre);
            if (d < reach) weight[k] = smooth(d * inverse) * weight[k];
        }
    }
    float bin_hz = rate / static_cast<float>(size);
    int radius = std::max({2, static_cast<int>(std::ceil(50.f / bin_hz)), static_cast<int>(std::ceil((f0 * 0.35f) / bin_hz))});
    std::vector<float> shape(bins);
    for (int k = 0; k < bins; k++) {
        float weights = 0, weighted = 0;
        for (int o = -radius; o <= radius; o++) {
            int index = k + o;
            if (index < 0) index = -index;
            if (index >= bins) index = 2 * bins - index - 2;
            weights = weights + weight[index];
            weighted = weighted + weight[index] * power[index];
        }
        shape[k] = std::sqrt(weighted / std::max(weights, 1e-06f));
    }
    float corner = period * 1.5f;
    inverse = 1.f / std::max(corner, 1e-06f);
    for (int k = 0; k <= std::min(static_cast<int>(std::ceil(corner)), bins - 1); k++)
        shape[k] = std::sqrt(smooth(std::min(static_cast<float>(k) * inverse, 1.f))) * shape[k];

    std::vector<Complex> spectrum(bins);
    spectrum[0] = (random() & 0x80000000u ? -1.f : 1.f) * shape[0];
    for (int k = 1; k < bins - 1; k++) {
        float angle = static_cast<float>(random() >> 8) * 3.7450704e-07f;
        spectrum[k] = {std::cos(angle) * shape[k], std::sin(angle) * shape[k]};
    }
    spectrum[bins - 1] = (random() & 0x80000000u ? -1.f : 1.f) * shape[bins - 1];
    float mix = std::pow(std::min(amount, 1.f), 1.5f);
    residual_gain = std::cos(mix * 1.5707964f);
    float noise_gain = std::sin(mix * 1.5707964f) * 1.4142135f;
    for (auto& bin : spectrum) bin *= noise_gain;
    return to_signal(spectrum, size);
}

// Unvoiced stretches keep the unshifted render; this is the weight of the shifted one around them.
std::array<float, 2 * N> HarmonicSplit::State::crossfade(int64_t centre, bool& need_shifted, bool& need_plain) const {
    const int fade = std::min(static_cast<int>(static_cast<float>(Rate) * (CrossfadeMs * 0.001f)), Tail), span = 2 * N + 2 * fade, cap = span + 1;
    std::vector<int> distance(span);
    int run = cap;
    for (int i = 0; i < span; i++) distance[i] = run = voiced.at(centre - N - fade + i) < 0.5f ? std::min(run + 1, cap) : 0;
    run = cap;
    for (int i = span - 1; i >= 0; i--) {
        if (distance[i] == 0) {
            run = 0;
            continue;
        }
        run = std::min(run + 1, cap);
        distance[i] = std::min(distance[i], run);
    }
    std::array<float, 2 * N> weights;
    need_plain = false;
    need_shifted = false;
    for (int i = 0; i < 2 * N; i++) {
        int d = distance[fade + i];
        weights[i] = d >= fade ? 0.f : d != 0 ? 1.f - smooth(static_cast<float>(d) * (1.f / static_cast<float>(fade))) : 1.f;
        need_plain |= d != 0;
        need_shifted |= weights[i] > 0;
    }
    if (!need_plain) need_shifted = true;
    return weights;
}

HarmonicSplit::HarmonicSplit() : s_(std::make_unique<State>()) {}

HarmonicSplit::~HarmonicSplit() = default;

void HarmonicSplit::process(const Step& step, std::span<float> harmonic, std::span<float> aperiodic) {
    State& s = *s_;
    for (int i = 0; i < N; i++) {
        float phase = std::fmod(step.phase[i], TwoPi);
        if (phase < 0) phase += TwoPi;
        float advance = phase - s.previous_phase;
        if (advance < 0) advance += TwoPi;
        s.previous_phase = phase;
        float ratio = MinHz <= step.hz[i] && MinHz <= step.target_hz[i] ? step.target_hz[i] / step.hz[i] : 1.f;
        s.accumulated = ratio * advance + s.accumulated;
        while (s.accumulated >= TwoPi) s.accumulated = s.accumulated - TwoPi;
        s.wave.push(step.wave[i]);
        s.phase.push(phase);
        s.shifted_phase.push(s.accumulated);
        s.hz.push(step.hz[i]);
        s.target_hz.push(ratio * step.hz[i]);
        s.voiced.push(step.voiced);
        s.warp.push(step.warp);
        s.breath.push(step.breath);
    }

    const int64_t centre = s.wave.pos - Delay;
    const float f0 = s.hz.at(centre), target = s.target_hz.at(centre), warp = s.warp.at(centre), breath = s.breath.at(centre);
    const int length = f0 > 0 ? std::clamp(static_cast<int>((static_cast<float>(Rate) / f0) * 10.f + 0.5f), 2 * N + 2, MaxFft) : MaxFft;
    const int size = std::clamp(static_cast<int>(std::bit_ceil(static_cast<unsigned>(length))), 1024, MaxFft), half = length / 2, bins = size / 2 + 1;

    bool shifted = false;
    for (int k = -N; k < N && !shifted; k++) shifted = s.target_hz.at(centre + k) != s.hz.at(centre + k);
    std::array<float, 2 * N> weights;
    bool need_shifted = true, need_plain = false;
    if (shifted) weights = s.crossfade(centre, need_shifted, need_plain);

    std::array<float, 2 * N> block0{}, block1{};
    if (f0 < 0 || std::abs(f0) < 1e-06f || target < 0 || std::abs(target) < 1e-06f) {
        s.shifted_map.reset();
        s.plain_map.reset();
    } else {
        std::vector<double> buffer(size);
        for (int i = 0; i < length; i++) {
            float sample = static_cast<float>(s.window_at(static_cast<float>(i - half) / static_cast<float>(length))) * s.wave.at(centre - half + i);
            buffer[(i - half + size) % size] = sample;
        }
        auto spectrum = s.forward(buffer, size);
        float phase = s.phase.at(centre), shifted_phase = s.shifted_phase.at(centre);
        float source_offset = (phase > Pi ? TwoPi - phase : -phase) / (f0 * TwoPi);
        float target_offset = (shifted_phase > Pi ? TwoPi - shifted_phase : -shifted_phase) / (target * TwoPi);
        for (int k = 0; k < bins; k++) {
            float power = std::max(spectrum[k].real() * spectrum[k].real() + spectrum[k].imag() * spectrum[k].imag(), FLT_MIN);
            s.level[k] = std::log10(power) * 10.f;
        }
        int count = s.find_harmonics(spectrum, size, f0);
        auto envelope = s.envelope(bins, size, f0, count);
        Targets moved = s.targets(target, f0, envelope, size, count, warp, s.shifted_map);
        Targets plain = s.targets(f0, f0, envelope, size, count, warp, s.plain_map);
        auto model = s.harmonic_spectrum(size, length, f0, count);
        std::vector<Complex> residual(bins);
        for (int k = 0; k < bins; k++) residual[k] = spectrum[k] - model[k];
        std::vector<double> noise;
        if (breath > 0 && count > 1) {
            float residual_gain;
            noise = s.breath_noise(residual, size, length, f0, count, breath, residual_gain);
            for (auto& bin : residual) bin *= residual_gain;
        }
        auto render = [&](std::span<const Complex> source, std::array<float, 2 * N>& block) {
            std::vector<float> a, b;
            if (need_shifted) a = s.render(source, size, length, f0, source_offset, count, moved, target_offset);
            if (need_plain) b = s.render(source, size, length, f0, source_offset, count, plain, source_offset);
            for (int i = 0; i < 2 * N; i++) block[i] = !need_plain ? a[i] : need_shifted ? (1.f - weights[i]) * b[i] + weights[i] * a[i] : b[i];
        };
        render(model, block0);
        render(residual, block1);
        if (!noise.empty())
            for (int i = 0; i < 2 * N; i++) block1[i] = static_cast<float>(noise[(i - N + size) % size]) * s.sine[i] + block1[i];
    }
    for (int i = 0; i < N; i++) {
        harmonic[i] = s.previous_harmonic[N + i] + block0[i];
        aperiodic[i] = s.previous_aperiodic[N + i] + block1[i];
    }
    s.previous_harmonic = block0;
    s.previous_aperiodic = block1;
}

}
