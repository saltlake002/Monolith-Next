// -*- coding: utf-8 -*-
#pragma once

#include <stdint.h>
#include "core/gallery_store.h"
#include "core/telemetry_model.h"
#include "lvgl.h"

#ifdef __cplusplus
extern "C" {
#endif

void mode_gallery_create(lv_obj_t *parent);
void mode_gallery_set_active(bool active);
bool mode_gallery_fullscreen(void);
void mode_gallery_reclaim(int64_t now_us, bool sleeping);
void mode_gallery_show_slot(uint8_t slot);
uint8_t mode_gallery_selected_slot(void);
uint32_t mode_gallery_next_tick_ms(uint32_t idle_ms, int64_t tick_start_us);
void mode_gallery_update(const telemetry_snapshot_t *tel, bool visible);

#ifdef __cplusplus
}
#endif
