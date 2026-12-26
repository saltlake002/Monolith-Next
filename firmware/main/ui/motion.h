#pragma once
#include "lvgl.h"
void motion_sample(int64_t ts_us, int32_t val);
void motion_configure(lv_anim_t *anim, int64_t now);
void motion_reset(void);
