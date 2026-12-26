#pragma once
#include "esp_err.h"
#include "lvgl.h"
#include <malloc.h>
#define ESP_OK 0
#define BSP_LVGL_EVT_USER 1
#define heap_caps_aligned_alloc(a,n,flags) memalign(a,n)
#define bsp_lvgl_lock(ms) true
#define bsp_lvgl_unlock() ((void)0)
#define bsp_display_mark_swipe_start(t) ((void)(t))
#define bsp_display_set_brightness(x) ((void)(x))
#define bsp_display_set_rotation_180(x) ((void)(x))
extern bool sleeping;
extern lv_timer_t *ui_timer_sim;
#define bsp_display_set_sleep(x) (sleeping=(x))
#define bsp_display_is_sleeping() sleeping
#define bsp_lvgl_bind_ui_timer(t) (ui_timer_sim=(t))
#define bsp_lvgl_wake(e) do { if (ui_timer_sim) lv_timer_ready(ui_timer_sim); } while (0)
esp_err_t bsp_display_capture_lv_region(uint8_t *,size_t,int,int);
esp_err_t bsp_display_finish_swipe_seamless(const uint8_t *,size_t,int,int,int);
void bsp_display_clear_swipe_frame(void);
void bsp_display_set_swipe_frame(const uint8_t *,const uint8_t *,int,int,int,int);
