#pragma once

#include <bit>
#include <cmath>
#include <cstdint>
#include <memory>
#include <span>
#include <string_view>
#include <vector>

#include "openv7/json.hpp"

namespace openv7 {

namespace keys {
inline constexpr std::string_view Params = "3c77d931295c40d4d75d971398fee8a1";
inline constexpr std::string_view Dilations = "b028f94998d330bc643746f7a453feed";
inline constexpr std::string_view Pre = "932ef94a406f2ac2793fd98a2fe2e008";
inline constexpr std::string_view Layers = "60934ffa2a466aa4dea617defa78f36b";
inline constexpr std::string_view Conv = "3d8a9ac90f7ac150415ce60a7b3aea38";
inline constexpr std::string_view Skip = "88f599b6848cb38e980ea3467fbec4b6";
inline constexpr std::string_view Post = "ed68c4c9013230e898fe12529dc1a63e";
inline constexpr std::string_view PostWeight = "96e855e8076802b01546388bf18cd3c8";
inline constexpr std::string_view Final = "a3e0d41f3cb9977373f3e0fd64b59617";
inline constexpr std::string_view Weight = "30c16498ff30815c43d58f610a91f938";
inline constexpr std::string_view Bias = "c169d8ef47cc23f097ff312d08a6f829";
inline constexpr std::string_view Encoder = "c688ac0ef614fc2004874245946c9580";
}

namespace native_math {
inline float exp(float x) {
    float p = x * 1.442695f;
    float offset = p < 0 ? 1.0f : 0.0f;
    float q = std::fmax(p, -126.0f);
    float z = q - std::truncf(q) + offset;
    float v = (27.728024f / (4.8425255f - z) + q + 121.274055f - z * 1.4901291f) * 8388608.0f;
    return std::bit_cast<float>(static_cast<uint32_t>(static_cast<int64_t>(v)));
}

inline float tanh(float x) { return 2.0f / (exp(x * -2.0f) + 1.0f) - 1.0f; }
inline float sigmoid(float x) { return 1.0f / (exp(-x) + 1.0f); }
}

class PackedMatrix {
public:
    PackedMatrix(std::span<const float> w, int rows, int cols);
    void mul_add(std::span<const float> x, std::span<float> y) const;

private:
    int rows_ = 0, cols_ = 0;
    std::vector<float> packed_;
};

class GatedStack {
public:
    GatedStack(json::Value section, int inputs, int hidden, int outputs);

    static std::vector<float> kernel_major(std::span<const float> w, int hidden);

    int latency() const;

    std::vector<float> run(std::span<const float> x, int frames) const;

    std::vector<float> run_aligned(std::span<const float> x, int frames) const;

private:
    int inputs_, hidden_, skips_ = 0, outputs_;
    std::vector<int> dilations_;
    std::vector<float> pre_b_, post_b_, final_b_;
    std::vector<std::vector<float>> conv_b_;
    std::unique_ptr<PackedMatrix> pre_, post_, final_;
    std::vector<PackedMatrix> conv_, skip_;
};

}
