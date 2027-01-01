#pragma once
#include "legacy.h"
#ifdef USE_ARVEL
#include <generated.h>
#endif
#include <cstdint>
namespace migration {
inline std::int64_t limit(std::int64_t value, std::int64_t low, std::int64_t high) noexcept {
    return limit_value(value, low, high);
}
}
