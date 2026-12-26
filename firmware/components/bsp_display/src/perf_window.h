#pragma once

#include <stdint.h>

// One constant-cost write per observation. Only the PERF reader sorts its private copy.
enum { PERF_WINDOW = 120 };
typedef struct {
    uint32_t us[PERF_WINDOW];
    unsigned next, count;
} perf_window_t;

static inline void perf_push(perf_window_t *w, uint32_t us)
{
    w->us[w->next] = us;
    w->next = (w->next + 1) % PERF_WINDOW;
    if (w->count < PERF_WINDOW) ++w->count;
}

static inline uint32_t perf_percentile(const perf_window_t *sorted, unsigned p)
{
    if (!sorted->count || !p || p > 100) return 0;
    return sorted->us[(sorted->count * p + 99) / 100 - 1];
}

static inline void perf_sort(perf_window_t *w)
{
    for (unsigned i = 1; i < w->count; ++i) {
        uint32_t v = w->us[i];
        unsigned j = i;
        while (j && w->us[j - 1] > v) {
            w->us[j] = w->us[j - 1];
            --j;
        }
        w->us[j] = v;
    }
}
