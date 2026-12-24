#pragma once

#include <functional>

namespace openv7 {

void parallel_for(int count, const std::function<void(int, int)>& body);

}
