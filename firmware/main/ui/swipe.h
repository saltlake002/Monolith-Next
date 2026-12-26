#pragma once
#include "ui_manager.h"
void swipe_bind(lv_display_t *disp, lv_obj_t *scr, lv_obj_t *tiles, lv_obj_t **content,
                lv_obj_t *accent, lv_obj_t *dock, lv_obj_t *overlay, const uint8_t *active,
                void (*landing)(uint8_t, bool));
bool swipe_active(void);
bool swipe_poll(int64_t now);
bool swipe_frozen(uint8_t tile);
void swipe_set_fullscreen(bool fullscreen);
void swipe_shift(void);
void swipe_cancel(void);
void swipe_invalidate(int tile, bool drop_owner);
void swipe_jump(uint8_t mode, lv_anim_enable_t anim);
void swipe_prewarm(int64_t now);
void swipe_get_perf(ui_manager_perf_t *out);
