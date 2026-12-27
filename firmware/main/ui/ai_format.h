#pragma once

#include <stdint.h>
#include <stdio.h>

// The wire unit is a thousand tokens. Keep at most three significant digits
// and promote a rounded 1000 to the next unit, even at UINT64_MAX.
static inline void ui_format_tokens(uint64_t count, char *buf, size_t size)
{
    static const char units[] = "KMBTQEZ";
    if (!count) {
        snprintf(buf, size, "0");
        return;
    }
    unsigned unit = 0;
    unsigned remainder = 0;
    while (count >= 1000) {
        remainder = (unsigned)(count % 1000);
        count /= 1000;
        ++unit;
    }
    unsigned tenths = (unsigned)count * 10 + (remainder + 50) / 100;
    if (unit && tenths < 1000) {
        snprintf(buf, size, "%u.%u%c", tenths / 10, tenths % 10, units[unit]);
    } else if (count == 999 && remainder >= 500) {
        snprintf(buf, size, "1.0%c", units[unit + 1]);
    } else {
        snprintf(buf, size, "%u%c", (unsigned)count + (remainder >= 500), units[unit]);
    }
}

// Keep the four-digit clock legible. Its unit appears alongside the live status.
static inline const char *ui_format_elapsed(uint32_t seconds, char *buf, size_t size)
{
    if (seconds >= 360000) {
        snprintf(buf, size, "%uH", (unsigned)(seconds / 3600));
        return "HOURS";
    }
    const unsigned ticks = seconds >= 3600 ? seconds / 60 : seconds;
    snprintf(buf, size, "%02u:%02u", ticks / 60, ticks % 60);
    return seconds >= 3600 ? "HH:MM" : "MM:SS";
}
