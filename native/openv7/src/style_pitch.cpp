#include "openv7/style_pitch.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>

namespace openv7 {

namespace {

constexpr double Period = StylePitch::Period;

namespace key {
constexpr std::string_view Root = "54b41d56a2014ccfcc0c39ad7c738d62";
constexpr std::string_view Styles = "ef36833642dd7051a7f5e21b74cc9271";
constexpr std::string_view Vibrato = "7e6cf3cf3f0962bcb04820bf880df7b4";
constexpr std::string_view Technique = "0cdc7857a359ba7da6e402e1cd640b4d";
constexpr std::string_view Dips = "d7e027d3f628643939b23b7da2510824";
constexpr std::string_view Onsets = "09dbe6e1089626462c272b0549e79ce3";
// Long, ShortEnd, Short
constexpr std::string_view Presets[3] = {"26fcf957c4f653e75e77c5e27faa11c1", "672b3b11a89f940782fcc99e8aa4043c", "7dac4698836691b249c2fa3324acd8eb"};
// rate, depth, delay, attack_time, release_time
constexpr std::string_view PresetValues[5] = {"8f7636221607a2b2b6fe2a80a7f2a5c2", "8bb77a8286aa724496f19db8175eae9c", "c68735e715630c305be3669c1ca591aa",
                                              "aa4ba89f40b8d224ee16fe26e17f63f1", "0deaf4b26fc15e04330bb33256cb777e"};
// threshold_dur, max_dur, strength, overshoot_factor, up_depth_factor, down_depth_factor, min_root_dur, rest onset boost
constexpr std::string_view TechniqueValues[8] = {"0f09779497d014fff0cd7026b04e0005", "d49388ab9b817299d69ad0eed61b4e97", "e6bc9c1cdb3052338802c300b47f9969",
                                                 "efc8f400538c9aa31332dcc0578d3e5d", "e2cbda0dbc44b55c8c1f54771a398ecb", "54e4e66055dd0bdcec4a803070ee98dd",
                                                 "256975b36733b37db4a9bb96571b541a", "2551c860664b76a822d91ef3116eda15"};
}

const StringSet Vowels = {
    "-",      "7",      "@N",     "@U",     "@_n",    "@`",     "AN",     "AU",     "N",      "UN",     "a",      "aI",     "a_n",    "aa",
    "ae",     "ah",     "ao",     "aw",     "ay",     "a|CH",   "e",      "eh",     "ei",     "er",     "ey",     "i",      "i@U+0",  "i@U+1",
    "iAN+0",  "iAN+1",  "iAU+0",  "iAU+1",  "iE_n+0", "iE_n+1", "iE_r+0", "iE_r+1", "iN",     "iUN+0",  "iUN+1",  "i\\",    "i_n",    "i`",
    "ia+0",   "ia+1",   "ih",     "iy",     "i|CH",   "o",      "ow",     "oy",     "o|CH",   "u",      "u@N+0",  "u@N+1",  "u@_n+0", "u@_n+1",
    "uAN+0",  "uAN+1",  "ua+0",   "ua+1",   "uaI+0",  "uaI+1",  "ua_n+0", "ua_n+1", "uei+0",  "uei+1",  "uh",     "uo+0",   "uo+1",   "uw",
    "u|CH",   "wo",     "y",      "yE_r+0", "yE_r+1", "y_n",    "y{_n+0", "y{_n+1", "y|CH",
};

struct Record {
    double start, end;
    std::string name;
    float pitch;
    bool onset, nucleus;
};

struct Segment {
    float start, end, pitch;
    bool rest;
};

class XorShift {
public:
    double gaussian() {
        double total = 0;
        for (int i = 0; i < 12; i++) total += next();
        return (total - 25769803770.0) / 4294967295.0;
    }

private:
    uint32_t next() {
        uint32_t t = x_ ^ (x_ << 11);
        x_ = y_;
        y_ = z_;
        z_ = w_;
        return w_ = w_ ^ (w_ >> 19) ^ t ^ (t >> 8);
    }

    uint32_t x_ = 0xa1d31f49, y_ = 0x857194d4, z_ = 0x4a82ab01, w_ = 0xe3b21af0;
};

int round_frame(double x) { return static_cast<int>(x >= 0 ? std::floor(x + 0.5) : -std::floor(-x + 0.5)); }

std::vector<Record> preprocess(std::span<const Phoneme> phonemes) {
    std::vector<Record> merged;
    for (const auto& p : phonemes) {
        if (p.name == "br" && !merged.empty() && merged.back().name == "sil") merged.back().end = p.end;
        else merged.push_back({p.start, p.end, p.name == "br" ? "sil" : p.name, p.pitch, p.note_start, p.nucleus});
    }
    double last_end = merged.back().end;
    std::vector<Record> kept;
    for (auto& r : merged)
        if (0.001f <= r.end - r.start) kept.push_back(std::move(r));
    for (size_t k = 0; k + 1 < kept.size(); k++) kept[k].end = kept[k + 1].start;
    kept.back().end = last_end;
    return kept;
}

std::vector<float> pitch_curve(const std::vector<Record>& records, int n) {
    std::vector<float> output(n);
    int state = 0;
    for (size_t i = 0; i < records.size(); i++) {
        const auto& r = records[i];
        if (r.nucleus) state = 1;
        else if (!r.onset) {
            if (state == 1) state = 2;
        } else state = 0;
        int a = static_cast<int>(r.start / Period), b = std::min(static_cast<int>(std::ceil(r.end / Period)), n);
        float v = r.pitch;
        if (state == 0 && i >= 1) {
            size_t j = i - 1;
            while (!records[j].nucleus && j > 0) j--;
            v = std::min(v, records[j].pitch);
        }
        for (int f = std::max(a, 0); f < b; f++) output[f] = v;
    }
    return output;
}

std::vector<float> map_curve(const std::vector<Record>& records, int n, const StringMap<float>& table, float scale) {
    std::vector<float> output(n);
    int state = 0;
    for (const auto& r : records) {
        bool apply = false;
        if (r.nucleus) state = 1;
        else if (!r.onset) {
            if (state == 1) state = 2;
            else if (state == 0) apply = true;
        } else {
            state = 0;
            apply = true;
        }
        auto value = table.find(r.name);
        if (!apply || value == table.end()) continue;
        int a = std::max(static_cast<int>(std::floor(r.start / Period)), 0), b = std::min(static_cast<int>(std::ceil(r.end / Period)), n);
        for (int f = a; f < b; f++) output[f] = value->second * scale;
    }
    return output;
}

bool is_rest(std::string_view name) {
    if (name.size() > 3) return false;
    std::string lowered(name);
    for (char& c : lowered) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return lowered.empty() || lowered == "sil" || lowered == "br";
}

std::vector<Segment> segments(const std::vector<Record>& records) {
    std::vector<Segment> result;
    const auto& head = records[0];
    Segment current{static_cast<float>(head.start), static_cast<float>(head.end), head.pitch, is_rest(head.name)};
    for (size_t i = 1; i < records.size(); i++) {
        const auto& r = records[i];
        if (!r.nucleus) continue;
        float end = static_cast<float>(r.start);
        current.end = end;
        result.push_back(current);
        current = {end, end, r.pitch, is_rest(r.name)};
    }
    if (result.empty()) result.push_back(current);
    return result;
}

std::vector<float> hamming(int n) {
    std::vector<float> w(n);
    float sum = 0;
    for (int i = 0; i < n; i++) sum += w[i] = static_cast<float>(0.54 - 0.46 * std::cos(i * 6.2831855 / (n - 1)));
    for (float& v : w) v /= sum;
    return w;
}

std::vector<float> convolve_same(const std::vector<float>& x, const std::vector<float>& w) {
    int n = static_cast<int>(x.size()), m = static_cast<int>(w.size());
    std::vector<float> output(n);
    for (int k = 0; k < m; k++)
        for (int i = 0; i < n; i++) output[i] += x[std::clamp(i + k - m / 2, 0, n - 1)] * w[k];
    return output;
}

std::vector<float> smooth(const std::vector<Record>& records, const std::vector<float>& input) {
    static const std::vector<float> wide = hamming(17), narrow = hamming(11);
    static const std::vector<float> hann = [] {
        std::vector<float> w(11);
        for (int i = 0; i < 11; i++) w[i] = static_cast<float>(0.5 - 0.5 * std::cos(i * 6.2831855 / 10));
        return w;
    }();
    auto curve = convolve_same(input, wide);
    int n = static_cast<int>(curve.size());
    std::vector<float> mask(n);
    for (size_t k = 0; k + 1 < records.size(); k++) {
        if (!Vowels.contains(records[k].name) || !Vowels.contains(records[k + 1].name)) continue;
        int t = static_cast<int>(std::floor(records[k + 1].start / Period));
        if (t >= 0 && t < n) mask[t] = 1;
    }
    mask = convolve_same(mask, hann);
    auto smoothed = convolve_same(curve, narrow);
    for (int i = 0; i < n; i++) {
        float m = std::min(mask[i], 1.f);
        curve[i] = (1 - m) * curve[i] + m * smoothed[i];
    }
    return curve;
}

std::vector<float> noise_lerp(int n, int step, XorShift& rng, float scale) {
    int count = n / step;
    std::vector<float> g(count);
    for (float& v : g) v = static_cast<float>(rng.gaussian());
    std::vector<float> output(n);
    for (int b = 0; b < count; b++) {
        float g0 = g[b], g1 = g[std::min(b + 1, count - 1)];
        for (int k = 0; k < step && b * step + k < n; k++) output[b * step + k] = (static_cast<float>(k) / step * (g1 - g0) + g0) * scale;
    }
    return output;
}

struct Vibrato {
    std::vector<float> cap, rate, depth;
};

Vibrato vibrato_curves(const std::vector<Segment>& segs, const StylePitch::Style& style, int n, XorShift& rng) {
    Vibrato v{std::vector<float>(n), std::vector<float>(n), std::vector<float>(n)};
    std::vector<std::pair<int, int>> windows;
    const auto& long_preset = style.vibrato[0];
    float threshold = long_preset[2] + long_preset[3];
    for (size_t i = 0; i < segs.size(); i++) {
        float start = segs[i].start, end = segs[i].end;
        bool is_long = !(end - start <= threshold);
        const auto& preset = is_long ? long_preset : i + 1 < segs.size() && segs[i + 1].rest ? style.vibrato[1] : style.vibrato[2];
        float cap = is_long ? 8.f : 12.f;
        int lo = round_frame(static_cast<double>(preset[2] + start) / Period), hi = round_frame(static_cast<double>(end) / Period);
        int attack_end = std::min(static_cast<int>(preset[3] / Period + static_cast<float>(lo)), hi);
        int release_start = std::max(static_cast<int>(static_cast<float>(hi) - preset[4] / Period), attack_end);
        if (lo >= hi) continue;
        int m = hi - lo;
        std::vector<float> envelope(m, 1.f);
        if (lo < attack_end) {
            int count = std::min(attack_end - lo, m);
            for (int k = 0; k < count; k++) envelope[k] *= static_cast<float>(k) / count;
        }
        if (hi - release_start > 0) {
            int count = hi - (m >= hi - release_start ? release_start : lo);
            for (int k = 0; k < count; k++) envelope[release_start - lo + k] *= 1.f - static_cast<float>(k) / count;
        }
        auto noise = noise_lerp(m, 10, rng, 4);
        for (int k = 0; k < m; k++) {
            int f = lo + k;
            if (f < 0 || f >= n) continue;
            float depth = (envelope[k] * 0.1f * noise[k] + envelope[k]) * preset[1];
            v.depth[f] = depth;
            v.cap[f] = std::min(depth, cap);
            v.rate[f] = preset[0];
        }
        windows.emplace_back(lo, hi);
    }
    if (windows.empty()) {
        std::fill(v.rate.begin(), v.rate.end(), style.vibrato[2][0]);
        return v;
    }
    // The gaps before the first and after the last window hold frame numbers, as the engine leaves them.
    for (int f = 0; f < std::min(windows[0].first, n); f++) v.rate[f] = static_cast<float>(windows[0].first);
    for (size_t j = 0; j + 1 < windows.size(); j++) {
        int e = windows[j].second, next = windows[j + 1].first, count = next - e;
        for (int k = 0; k < count; k++) {
            if (e + k < 0 || e + k >= n || next >= n) continue;
            v.rate[e + k] = (1.f - static_cast<float>(k) / count) * v.rate[e + k] + static_cast<float>(k) / count * v.rate[next];
        }
    }
    for (int f = std::max(windows.back().second, 0); f < n; f++) v.rate[f] = static_cast<float>(windows.back().second);
    return v;
}

std::vector<float> technique_curve(const std::vector<Segment>& segs, const StylePitch::Style& style, int n) {
    const auto& p = style.technique;
    std::vector<float> output(n);
    for (size_t i = 0; i < segs.size(); i++) {
        const auto& s = segs[i];
        float duration = s.end - s.start;
        if (!(p[0] <= duration && duration != p[0])) continue;
        bool after_rest = i < 1 || segs[i - 1].rest;
        float previous = i < 1 ? s.pitch : segs[i - 1].pitch;
        float l = static_cast<float>(std::min(duration * 0.5, 0.5)) * 2;
        float scale = after_rest ? std::min(l * p[7] * l, 1.f) : l * l;
        float length, amplitude;
        if (s.pitch < previous) {
            length = std::max(p[6], scale * p[1]) * 0.5f;
            amplitude = scale * p[5];
        } else {
            length = std::max(p[6], scale * p[1]);
            amplitude = scale * p[4];
        }
        int a = std::max(round_frame(static_cast<double>(s.start) / Period), 0), b = std::min(round_frame(static_cast<double>(s.start + length) / Period), n);
        int count = b - a;
        for (int k = 0; k < count; k++) {
            double w = (0.5 - std::cos(k * 6.2831855 / count) * 0.5) * (1.f - p[3]) + p[3] - p[3] * 2.0 * k / count;
            output[a + k] -= amplitude * p[2] * static_cast<float>(w);
        }
    }
    return output;
}

}

StylePitch::StylePitch(json::Value root) {
    for (auto node : root.get_property(key::Root).get_property(key::Styles).enumerate_array()) {
        Style style;
        auto vibrato = node.get_property(key::Vibrato);
        for (int i = 0; i < 3; i++)
            for (int k = 0; k < 5; k++) style.vibrato[i][k] = vibrato.get_property(key::Presets[i]).get_property(key::PresetValues[k]).get_single();
        auto technique = node.get_property(key::Technique);
        for (int k = 0; k < 8; k++) style.technique[k] = technique.get_property(key::TechniqueValues[k]).get_single();
        for (auto m : node.get_property(key::Dips).enumerate_object()) style.dips[std::string(m.name)] = m.value.get_single();
        for (auto m : node.get_property(key::Onsets).enumerate_object()) style.onsets[std::string(m.name)] = m.value.get_single();
        styles_.push_back(std::move(style));
    }
    if (styles_.empty()) throw InvalidDataError("The pitch model lists no styles.");
}

StylePitch::Curves StylePitch::run(std::span<const Phoneme> phonemes, int style_index) const {
    const Style& style = styles_[std::clamp(style_index, 0, styles() - 1)];
    int n = static_cast<int>(phonemes.back().end / Period);
    auto records = preprocess(phonemes);
    XorShift rng;
    auto segs = segments(records);
    auto vibrato = vibrato_curves(segs, style, n, rng);
    auto base = smooth(records, pitch_curve(records, n));
    auto dip = smooth(records, map_curve(records, n, style.dips, 1));
    auto onset = map_curve(records, n, style.onsets, 2);
    auto technique = smooth(records, technique_curve(segs, style, n));
    auto depth = smooth(records, vibrato.depth), cap = smooth(records, vibrato.cap);
    Curves curves{std::vector<float>(n), std::vector<float>(n)};
    float phase = 0;
    for (int i = 0; i < n; i++) {
        float s = std::sin(phase);
        curves.f0[i] = (((base[i] + dip[i]) + technique[i]) + onset[i]) + depth[i] * s;
        curves.residual[i] = (depth[i] - std::min(depth[i], cap[i])) * s;
        phase = std::fmod(vibrato.rate[i] * 6.2831855f * 0.005f + phase, 6.2831855f);
    }
    return curves;
}

}
