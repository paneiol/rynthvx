#pragma once

#include <array>
#include <span>
#include <vector>

#include "openv7/json.hpp"
#include "openv7/types.hpp"
#include "openv7/util.hpp"

namespace openv7 {

class StylePitch {
public:
    static constexpr double Period = 0.005;

    explicit StylePitch(json::Value root);

    int styles() const { return static_cast<int>(styles_.size()); }

    struct Curves {
        std::vector<float> f0;
        std::vector<float> residual;
    };

    Curves run(std::span<const Phoneme> phonemes, int style) const;

    struct Style {
        std::array<std::array<float, 5>, 3> vibrato;
        std::array<float, 8> technique;
        StringMap<float> dips, onsets;
    };

private:
    std::vector<Style> styles_;
};

}
