#pragma once
#include <stdbool.h>
#include <stdint.h>

typedef struct {
    uint32_t accent;
    uint8_t cpu_alert, gpu_alert, mode, face, brightness, gal_slot;
    bool light, rotated;
} device_preferences_t;

device_preferences_t preferences_init(void);
void preferences_submit(const device_preferences_t *prefs);
