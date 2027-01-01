#include "legacy.h"
int64_t limit_value(int64_t value, int64_t low, int64_t high) {
    return value < low ? low : (value > high ? high : value);
}
