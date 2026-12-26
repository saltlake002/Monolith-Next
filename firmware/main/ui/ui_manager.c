// -*- coding: utf-8 -*-
// Monolith OS v5.0 无顶栏 60Hz 多模态主管理器
// 底部 5 模态 Dock：0=MON(内含 4 套表盘) | 1=AUD(声学频谱+Hi-Fi中控) | 2=GAL | 3=AI(状态灯塔) | 4=TKN(额度与Token账本)
// 零设置页：全部系统配置由 PC 端 Monolith Studio 统管；副屏专注展示与高频交互。

#include "ui_manager.h"
#include "bsp_display.h"
#include "bsp_touch.h"
#include "comm/usb_link.h"
#include "core/ai_store.h"
#include "core/audio_store.h"
#include "core/telemetry_store.h"
#include "widgets/ui_base.h"
#include "scenes.h"
#include "mode_gallery.h"
#include "swipe.h"
#include "widgets/ui_dock.h"

#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/portmacro.h"

#define UI_MODE_COUNT        UI_DOCK_COUNT
#define UI_WATCHFACE_COUNT   4
#define STATE_TX_DEBOUNCE_US 200000LL
#define OFFLINE_DIM_MS       30000U
#define OFFLINE_SLEEP_MS     180000U
#define OFFLINE_DIM_BL_PCT   8U
#define PIXEL_SHIFT_PERIOD   (10LL * 60LL * 1000000LL)

static const char *TAG = "ui_manager";
static const char *s_mode_labels[UI_MODE_COUNT] = UI_DOCK_LABELS;

static bool s_prefs_dirty;
static uint8_t s_brightness;
static lv_obj_t *s_scr = NULL;
static lv_obj_t *s_top_accent_bar = NULL;
static lv_obj_t *s_tileview = NULL;
static ui_dock_t s_dock;
static lv_obj_t *s_tiles[UI_MODE_COUNT] = {0};
static lv_obj_t *s_tile_content[UI_MODE_COUNT] = {0};

// USB OTA 全屏浮层
static lv_obj_t *s_ota_overlay = NULL;
static lv_obj_t *s_ota_pct_lbl = NULL;
static lv_obj_t *s_ota_status_lbl = NULL;
static lv_obj_t *s_ota_bar_fill = NULL;

static uint8_t s_cur_mode = 0;    // 0=MON, 1=AUD, 2=GAL, 3=AI, 4=TKN
static uint8_t s_active_face = 0; // 0=SWISS, 1=BRAUN, 2=MATRIX, 3=AVIONICS
static uint8_t s_preferred_mode;
static uint8_t s_gal_slot = GALLERY_CLOCK_SLOT;
typedef struct {
    uint32_t seq;
    uint8_t preferred, mode, face;
    bool dim;
} scene_request_t;
static portMUX_TYPE s_scene_lock = portMUX_INITIALIZER_UNLOCKED;
static scene_request_t s_request;
static uint32_t s_ack_pending;
static bool s_programmatic;
static bool s_rot180 = false;
static bool s_auto_slept = false;
static bool s_offline_dimmed = false;
static uint8_t s_pre_dim_mode = 0;
static bool s_state_tx_dirty = false;
static int64_t s_state_tx_since_us = 0;
static float s_alert_pulse_phase = 0.0f;
static lv_color_t s_accent_col = {0};

// 跨线程原子请求
static atomic_int s_req_face = -1;
static atomic_int s_req_mode = -1;
static atomic_int s_req_dim = -1;
static bool s_host_dim;
void ui_manager_request_dim(bool dim)
{
    atomic_store(&s_req_dim, dim);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

static void apply_effective_brightness(void)
{
    uint8_t b = s_brightness;
    (void)bsp_display_set_brightness(s_host_dim && b > 35 ? 35 : b);
}

static atomic_int s_req_bl = -1;
static atomic_int s_req_sleep = -1;
static atomic_int s_req_rot180 = -1;
static atomic_int s_req_light = -1;
static atomic_int s_req_lock = -1;
static atomic_int s_req_gal_slot = -1;
static atomic_bool s_req_theme_save = false;
static atomic_bool s_req_live_wake = false;

static portMUX_TYPE s_ota_ui_lock = portMUX_INITIALIZER_UNLOCKED;
static bool s_ota_ui_dirty = false;
static bool s_ota_ui_active = false;
static uint8_t s_ota_ui_pct = 0;
static char s_ota_ui_text[64] = {0};

static int64_t s_last_tick_us = 0;
static int64_t s_last_shift_us = 0;
static uint32_t s_last_bg_sync_ver = UINT32_MAX;
static uint32_t s_last_config_ver = UINT32_MAX;

static void on_touch_wake_cb(void)
{
    atomic_store(&s_req_sleep, 2); // Explicit touch, distinct from host wake.
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

static void on_audio_action_cb(const char *action_cmd)
{
    if (action_cmd == NULL || action_cmd[0] == '\0') {
        return;
    }
    usb_link_emit_action(action_cmd);
}

static void schedule_state_tx(void)
{
    s_ack_pending = 0;
    s_state_tx_dirty = true;
    s_state_tx_since_us = esp_timer_get_time();
}

static void flush_state_tx_if_dirty(int64_t now_us)
{
    if (!s_state_tx_dirty || (now_us - s_state_tx_since_us < STATE_TX_DEBOUNCE_US)) {
        return;
    }
    if (usb_link_emit_state(s_active_face, s_brightness, ui_theme_is_light(), s_rot180, s_preferred_mode)) {
        s_state_tx_dirty = false;
    }
}

static void apply_rot180_in_lvgl(bool rot180)
{
    if (rot180 == s_rot180) return;
    s_rot180 = rot180;
    s_prefs_dirty = true;
    bsp_display_set_rotation_180(rot180);
    bsp_touch_set_rotation_180(rot180);
    if (s_scr != NULL) {
        lv_obj_invalidate(s_scr);
    }
}

static void jump_to_mode(uint8_t mode_idx, lv_anim_enable_t anim, bool mark_dirty);

static void restore_from_offline_dim(void)
{
    if (!s_offline_dimmed) return;
    s_offline_dimmed = false;
    apply_effective_brightness();
    if (s_pre_dim_mode < UI_MODE_COUNT && s_cur_mode != s_pre_dim_mode) {
        jump_to_mode(s_pre_dim_mode, LV_ANIM_OFF, false);
    }
}

static void apply_sleep_in_lvgl(bool sleep, bool is_auto)
{
    if (sleep) {
        swipe_cancel();
        s_auto_slept = is_auto;
        bsp_touch_set_sleep_intercept(true, on_touch_wake_cb);
        (void)bsp_display_set_sleep(true);
    } else {
        s_auto_slept = false;
        bsp_touch_set_sleep_intercept(false, NULL);
        (void)bsp_display_set_sleep(false);
        restore_from_offline_dim();
        if (s_scr != NULL) {
            lv_obj_invalidate(s_scr);
        }
    }
}


static void apply_mon_face_visibility(uint8_t face_idx, bool mark_dirty)
{
    if (face_idx >= UI_WATCHFACE_COUNT) return;
    const bool changed = face_idx != s_active_face;
    if (mark_dirty && changed) {
        s_prefs_dirty = true;
    }
    s_active_face = face_idx;
    scenes_select_face(face_idx);
    if (changed) {
        // 隐藏表盘无需每秒排版，在重新显示或被滑动快照捕获之前补齐数据。
        telemetry_snapshot_t snap;
        telemetry_store_get_snapshot(&snap);
        scenes_update_face(&snap);
        swipe_invalidate(0, false);
    }
}

static void remember_mode(uint8_t mode_idx)
{
    if (mode_idx != s_preferred_mode) {
        s_preferred_mode = mode_idx;
        s_prefs_dirty = true;
    }
}

static void update_nav_indicators(uint8_t mode_idx, bool mark_dirty)
{
    if (mark_dirty) remember_mode(mode_idx);
    s_cur_mode = mode_idx;
    mode_gallery_set_active(mode_idx == 2);
    swipe_set_fullscreen(mode_gallery_fullscreen());
    ui_dock_select(&s_dock, mode_idx, s_accent_col);
}

static void jump_to_mode(uint8_t mode_idx, lv_anim_enable_t anim, bool mark_dirty)
{
    if (mode_idx >= UI_MODE_COUNT) return;
    s_programmatic = true;
    swipe_jump(mode_idx, anim);
    update_nav_indicators(mode_idx, mark_dirty);
    s_programmatic = false;
}

static void on_swipe_landing(uint8_t mode, bool unused)
{
    (void)unused;
    // The LVGL VALUE_CHANGED event can arrive after the visual hand-off.
    // A programmatic jump already updated s_cur_mode at its start.
    if (!s_programmatic && mode != s_cur_mode) {
        update_nav_indicators(mode, true);
        schedule_state_tx();
    }
}

static void on_tile_changed(lv_event_t *e)
{
    (void)e;
    if (s_programmatic) return;
    lv_obj_t *active = lv_tileview_get_tile_active(s_tileview);
    for (uint8_t i = 0; i < UI_MODE_COUNT; i++) {
        if (s_tiles[i] == active) {
            const uint8_t prev = s_cur_mode;
            if (i != prev) {
                update_nav_indicators(i, true);
                schedule_state_tx();
            }
            break;
        }
    }
}

static void on_nav_btn_clicked(lv_event_t *e)
{
    const uint8_t idx = (uint8_t)(uintptr_t)lv_event_get_user_data(e);
    if (idx == 0 && s_cur_mode == 0) {
        // 已处于 MON 模态时再次点按 MON，便捷顺手轮切 4 套表盘并同步回电脑 Studio
        const uint8_t next_face = (uint8_t)((s_active_face + 1U) % UI_WATCHFACE_COUNT);
        remember_mode(0);
        apply_mon_face_visibility(next_face, true);
        schedule_state_tx();
        return;
    }
    jump_to_mode(idx, LV_ANIM_ON, true);
    schedule_state_tx();
}

static void on_gallery_view_changed(lv_event_t *e)
{
    (void)e;
    swipe_invalidate(2, false);
    swipe_set_fullscreen(mode_gallery_fullscreen());
}

static void populate_all_modes(void)
{
    for (uint8_t i = 0; i < UI_MODE_COUNT; i++) {
        lv_obj_set_style_bg_color(s_tiles[i], UI_COLOR_BG, 0);
        lv_obj_set_style_bg_opa(s_tiles[i], LV_OPA_COVER, 0);
        lv_obj_set_style_pad_all(s_tiles[i], 0, 0);
        lv_obj_clear_flag(s_tiles[i], LV_OBJ_FLAG_SCROLLABLE);

        // 实时内容层（静止态可见；滑动期间隐藏并交由 PPA 硬件直出合成）
        lv_obj_t *content = lv_obj_create(s_tiles[i]);
        lv_obj_set_pos(content, 0, 0);
        lv_obj_set_size(content, UI_SCREEN_W, i == 2 ? UI_SCREEN_H : UI_CONTENT_H);
        lv_obj_set_style_bg_color(content, UI_COLOR_BG, 0);
        lv_obj_set_style_bg_opa(content, LV_OPA_COVER, 0);
        lv_obj_set_style_border_width(content, 0, 0);
        lv_obj_set_style_radius(content, 0, 0);
        lv_obj_set_style_pad_all(content, 0, 0);
        lv_obj_clear_flag(content, LV_OBJ_FLAG_SCROLLABLE);
        s_tile_content[i] = content;
    }

    scenes_create(s_tile_content, s_active_face, on_audio_action_cb);
    lv_obj_add_event_cb(s_tile_content[2], on_gallery_view_changed, LV_EVENT_VALUE_CHANGED, NULL);
}

static void apply_light_theme_in_lvgl(bool light, bool notify_host)
{
    if (light == ui_theme_is_light()) return;
    ui_theme_set_light(light);
    s_prefs_dirty = true;
    if (notify_host) {
        schedule_state_tx();
    }

    telemetry_snapshot_t snap = {0};
    telemetry_store_get_snapshot(&snap);
    ai_snapshot_t ai = {0};
    ai_store_get_snapshot(&ai);
    s_accent_col = ui_accent_color(snap.accent_rgb);

    if (s_scr != NULL) {
        lv_obj_set_style_bg_color(s_scr, UI_COLOR_BG, 0);
    }
    if (s_tileview != NULL) {
        lv_obj_set_style_bg_color(s_tileview, UI_COLOR_BG, 0);
    }
    ui_dock_restyle(&s_dock);

    swipe_cancel();
    swipe_invalidate(-1, true);
    for (uint8_t i = 0; i < UI_MODE_COUNT; i++) {
        if (s_tiles[i] != NULL) {
            lv_obj_clean(s_tiles[i]);
        }
        s_tile_content[i] = NULL;
    }
    populate_all_modes();
    if (s_gal_slot != GALLERY_CLOCK_SLOT) {
        mode_gallery_show_slot(s_gal_slot);
    }
    update_nav_indicators(s_cur_mode, false);

    s_last_bg_sync_ver = UINT32_MAX;
    s_last_config_ver = UINT32_MAX;
    scenes_refresh(&snap, &ai, s_cur_mode, true, NULL);

    if (s_scr != NULL) {
        lv_obj_invalidate(s_scr);
    }
    ESP_LOGI(TAG, "已切换主题为 %s", light ? "白色 (Gallery White #FFFFFF)" : "纯黑 (#000000)");
}

static void create_ota_overlay(lv_obj_t *scr)
{
    s_ota_overlay = lv_obj_create(scr);
    lv_obj_set_size(s_ota_overlay, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_pos(s_ota_overlay, 0, 0);
    lv_obj_set_style_bg_color(s_ota_overlay, lv_color_hex(0x000000), 0);
    lv_obj_set_style_bg_opa(s_ota_overlay, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(s_ota_overlay, 0, 0);
    lv_obj_set_style_radius(s_ota_overlay, 0, 0);
    lv_obj_set_style_pad_all(s_ota_overlay, 0, 0);
    lv_obj_clear_flag(s_ota_overlay, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_add_flag(s_ota_overlay, LV_OBJ_FLAG_HIDDEN);

    lv_obj_t *hdr = ui_create_label(s_ota_overlay, "MONOLITH // USB OTA", &font_monolith_16, lv_color_hex(0x78787C), 4);
    lv_obj_align(hdr, LV_ALIGN_CENTER, 0, -160);

    s_ota_pct_lbl = ui_create_label(s_ota_overlay, "0%", &font_monolith_144, lv_color_hex(0xF5F5F3), 0);
    lv_obj_set_style_text_letter_space(s_ota_pct_lbl, -4, 0);
    lv_obj_align(s_ota_pct_lbl, LV_ALIGN_CENTER, 0, -30);

    lv_obj_t *track = lv_obj_create(s_ota_overlay);
    lv_obj_set_size(track, 340, 8);
    lv_obj_align(track, LV_ALIGN_CENTER, 0, 96);
    lv_obj_set_style_bg_color(track, lv_color_hex(0x1C1C1E), 0);
    lv_obj_set_style_bg_opa(track, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(track, 0, 0);
    lv_obj_set_style_radius(track, 0, 0);
    lv_obj_set_style_pad_all(track, 0, 0);

    s_ota_bar_fill = lv_obj_create(track);
    lv_obj_set_size(s_ota_bar_fill, 0, 8);
    lv_obj_set_pos(s_ota_bar_fill, 0, 0);
    lv_obj_set_style_bg_color(s_ota_bar_fill, UI_COLOR_RED, 0);
    lv_obj_set_style_bg_opa(s_ota_bar_fill, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(s_ota_bar_fill, 0, 0);
    lv_obj_set_style_radius(s_ota_bar_fill, 0, 0);

    s_ota_status_lbl = ui_create_label(s_ota_overlay, "PREPARING...", &font_monolith_16, lv_color_hex(0xA0A09E), 2);
    lv_obj_align(s_ota_status_lbl, LV_ALIGN_CENTER, 0, 146);

    lv_obj_t *warn = ui_create_label(s_ota_overlay, "DO NOT UNPLUG USB CABLE", &font_monolith_14, lv_color_hex(0x525256), 3);
    lv_obj_align(warn, LV_ALIGN_CENTER, 0, 210);
}

static void sync_ota_overlay_if_dirty(void)
{
    bool dirty = false, active = false;
    uint8_t pct = 0;
    char text[64] = {0};

    portENTER_CRITICAL(&s_ota_ui_lock);
    if (s_ota_ui_dirty) {
        dirty = true;
        s_ota_ui_dirty = false;
        active = s_ota_ui_active;
        pct = s_ota_ui_pct;
        memcpy(text, s_ota_ui_text, sizeof(text));
    }
    portEXIT_CRITICAL(&s_ota_ui_lock);

    if (!dirty || s_ota_overlay == NULL) return;

    if (active) {
        swipe_cancel();
        if (bsp_display_is_sleeping()) {
            apply_sleep_in_lvgl(false, false);
        }
        lv_obj_clear_flag(s_ota_overlay, LV_OBJ_FLAG_HIDDEN);
        lv_obj_move_foreground(s_ota_overlay);
        char pbuf[16];
        snprintf(pbuf, sizeof(pbuf), "%u%%", pct);
        ui_label_set_text_if_changed(s_ota_pct_lbl, pbuf);
        ui_label_set_text_if_changed(s_ota_status_lbl, text[0] ? text : "UPDATING...");
        ui_set_bar_if_changed(s_ota_bar_fill, (int32_t)((uint32_t)pct * 340U / 100U), s_accent_col);
    } else {
        lv_obj_add_flag(s_ota_overlay, LV_OBJ_FLAG_HIDDEN);
    }
}

static atomic_bool s_tick_seen;
bool ui_manager_tick_seen(void) { return atomic_load(&s_tick_seen); }

// 降低静态页面的模型和格式化频率。LVGL 触控和滚动动画仍独立按事件调度。
#define UI_FRAME_MS 16U
#define UI_IDLE_MS 100U
#define UI_SLEEP_MS 1000U
static uint32_t s_ui_period = UI_FRAME_MS;

static void set_cadence(lv_timer_t *timer, uint32_t ms)
{
    if (s_ui_period != ms) {
        lv_timer_set_period(timer, ms);
        s_ui_period = ms;
    }
}

static uint32_t next_ui_period(const telemetry_snapshot_t *snap, bool alert)
{
    if (alert || swipe_active()) return UI_FRAME_MS;
    if (s_cur_mode != 0) return scenes_period(s_cur_mode, s_last_tick_us, UI_FRAME_MS, UI_IDLE_MS);
    // 遥测平滑收敛后，等待下一包 USB 主动唤醒。浮点误差最多延后降频。
    if (snap->mode == TELEMETRY_MODE_DEMO ||
        snap->smooth.valid != snap->raw.valid ||
        memcmp((const uint8_t *)&snap->smooth + offsetof(telemetry_metrics_t, cpu_usage),
               (const uint8_t *)&snap->raw + offsetof(telemetry_metrics_t, cpu_usage),
               sizeof(snap->raw) - offsetof(telemetry_metrics_t, cpu_usage)) != 0) return UI_FRAME_MS;
    return UI_IDLE_MS;
}

static void ui_tick_timer_cb(lv_timer_t *timer)
{
    if (!atomic_load(&s_tick_seen)) atomic_store(&s_tick_seen, true);
    const int64_t now = esp_timer_get_time();
    const bool was_paused = s_ui_period == UI_SLEEP_MS || bsp_display_is_sleeping();
    const float dt = (!was_paused && s_last_tick_us > 0) ? ((float)(now - s_last_tick_us) / 1000000.0f) : 0.0167f;
    s_last_tick_us = now;

    // 1. 优先消费 OTA 进度浮层
    sync_ota_overlay_if_dirty();
    if (s_ota_overlay != NULL && !lv_obj_has_flag(s_ota_overlay, LV_OBJ_FLAG_HIDDEN)) {
        set_cadence(timer, UI_SLEEP_MS);
        return;
    }

    // 2. 消费跨线程控制请求
    const int rsleep = atomic_exchange(&s_req_sleep, -1);
    static int64_t touch_until_us;
    static int64_t last_contact;
    const bool contact = atomic_exchange(&s_req_live_wake, false);
    if (contact) last_contact = now;
    if (rsleep == 2) touch_until_us = now + 30000000LL;
    if (rsleep >= 0 && rsleep <= 2) {
        apply_sleep_in_lvgl(rsleep == 1, false);
    } else if (contact && bsp_display_is_sleeping() && s_auto_slept) {
        apply_sleep_in_lvgl(false, false);
    }
    const int rrot = atomic_exchange(&s_req_rot180, -1);
    if (rrot == 0 || rrot == 1) {
        apply_rot180_in_lvgl(rrot == 1);
    }
    const int rlight = atomic_exchange(&s_req_light, -1);
    if (rlight >= 0 && rlight <= 3) {
        apply_light_theme_in_lvgl((rlight & 1) != 0, rlight >= 2);
    }
    const int rlock = atomic_exchange(&s_req_lock, -1);
    if (rlock == 0 || rlock == 1) {
        bsp_touch_set_locked(rlock == 1);
    }
    portENTER_CRITICAL(&s_scene_lock);
    const scene_request_t target = s_request;
    s_request.seq = 0;
    portEXIT_CRITICAL(&s_scene_lock);
    if (target.seq && !s_state_tx_dirty) {
        // One UI transaction, with a distinct durable preference for temporary scenes.
        remember_mode(target.preferred);
        if (s_offline_dimmed) s_pre_dim_mode = target.mode;
        if (s_active_face != target.face) apply_mon_face_visibility(target.face, true);
        if (s_cur_mode != target.mode) {
            jump_to_mode(target.mode, bsp_display_is_sleeping() ? LV_ANIM_OFF : LV_ANIM_ON, false);
        }
        s_host_dim = target.dim;
        if (!s_offline_dimmed) apply_effective_brightness();
        s_ack_pending = target.seq;
    }
    const int rface = atomic_exchange(&s_req_face, -1);
    if (rface >= 0 && rface < UI_WATCHFACE_COUNT) {
        apply_mon_face_visibility((uint8_t)rface, true);
        if (s_cur_mode != 0) {
            jump_to_mode(0, LV_ANIM_ON, true);
        }
    }
    const int rmode = atomic_exchange(&s_req_mode, -1);
    if (rmode >= 0 && rmode < UI_MODE_COUNT) {
        jump_to_mode((uint8_t)rmode, LV_ANIM_ON, true);
    }
    mode_gallery_reclaim(now, bsp_display_is_sleeping());
    const int rgal = atomic_exchange(&s_req_gal_slot, -1);
    if ((rgal >= 0 && rgal < (int)GALLERY_MAX_SLOTS) ||
        rgal == (int)GALLERY_CLIP_SLOT ||
        rgal == (int)GALLERY_CLOCK_SLOT) {
        jump_to_mode(2, LV_ANIM_ON, true);
        mode_gallery_show_slot((uint8_t)rgal);
        swipe_invalidate(2, false);
        schedule_state_tx();
    }
    const int rb = atomic_exchange(&s_req_bl, -1);
    const int dim = atomic_exchange(&s_req_dim, -1);
    if (dim >= 0) s_host_dim = dim != 0;
    if (rb >= 0 && rb <= 100 && rb != s_brightness) {
        s_brightness = (uint8_t)rb;
        s_prefs_dirty = true;
    }
    if ((dim >= 0 || rb >= 0) && !s_offline_dimmed) apply_effective_brightness();
    if (atomic_exchange(&s_req_theme_save, false)) {
        s_prefs_dirty = true;
    }

    if (s_ack_pending && !swipe_active() && !s_state_tx_dirty) {
        if (usb_link_emit_applied(s_ack_pending, s_preferred_mode, s_cur_mode, s_active_face, s_host_dim)) {
            s_ack_pending = 0;
        }
    }
    flush_state_tx_if_dirty(now);
    const uint8_t cur_gal = mode_gallery_selected_slot();
    if (cur_gal != s_gal_slot) {
        s_gal_slot = cur_gal;
        s_prefs_dirty = true;
    }
    if (s_prefs_dirty) {
        telemetry_snapshot_t settings;
        telemetry_store_get_snapshot(&settings);
        const device_preferences_t prefs = {
            .mode = s_preferred_mode, .face = s_active_face,
            .brightness = s_brightness, .gal_slot = s_gal_slot,
            .rotated = s_rot180, .light = ui_theme_is_light(),
            .accent = settings.accent_rgb, .cpu_alert = settings.cpu_alert_c,
            .gpu_alert = settings.gpu_alert_c,
        };
        preferences_submit(&prefs);
        s_prefs_dirty = false;
    }

    if (bsp_display_is_sleeping()) {
        set_cadence(timer, s_state_tx_dirty ? UI_IDLE_MS : UI_SLEEP_MS);
        return;
    }

    // 3. 按实际经过时间推进监控与音频。
    telemetry_store_tick(dt);
    telemetry_snapshot_t snap = {0};
    telemetry_store_get_snapshot(&snap);

    // 不可见的频谱无需逐帧计算 32 段指数平滑。低频维护峰值和超时。
    static int64_t last_audio_us;
    const int64_t audio_elapsed = now - last_audio_us;
    if (s_cur_mode == 1 || audio_elapsed >= 100000 || was_paused) {
        audio_store_tick((float)audio_elapsed * 1e-6f, snap.mode == TELEMETRY_MODE_DEMO);
        last_audio_us = now;
    }

    // 滑动期冻结控件重绘；滚动结束事件丢失时，空闲 150ms 后恢复。
    if (swipe_poll(now)) {
        set_cadence(timer, UI_FRAME_MS);
        return;
    }

    ai_snapshot_t ai = {0};
    ai_store_expire(now);
    ai_store_get_snapshot(&ai);
    scenes_tick(s_cur_mode, dt, &ai);

    // 两级 PC 离线守护：断连 30s 平滑降暗切夜间翻页钟（不写 NVS）；断连 180s 彻底息屏防烧屏；PC 回连秒醒
    const int64_t age_ms = last_contact ? (now - last_contact) / 1000LL : 0;
    if (contact && s_offline_dimmed) {
        restore_from_offline_dim();
    } else if (last_contact && !snap.demo_forced && now >= touch_until_us) {
        if (age_ms >= OFFLINE_SLEEP_MS) {
            apply_sleep_in_lvgl(true, true);
            set_cadence(timer, UI_SLEEP_MS);
            return;
        } else if (age_ms >= OFFLINE_DIM_MS && !s_offline_dimmed) {
            s_offline_dimmed = true;
            s_pre_dim_mode = s_cur_mode;
            (void)bsp_display_set_brightness(OFFLINE_DIM_BL_PCT);
            if (s_cur_mode != 2) {
                jump_to_mode(2, LV_ANIM_ON, false);
            }
        }
    }

    const bool cfg_changed = (snap.config_version != s_last_config_ver);
    if (cfg_changed) {
        s_last_config_ver = snap.config_version;
        s_accent_col = ui_accent_color(snap.accent_rgb);
        update_nav_indicators(s_cur_mode, false);
        swipe_invalidate(-1, false);
    }

    // 顶部 2px 状态光带：高温红警 60Hz 呼吸 > AI 完成/待确认绿橙脉冲 > LIVE 信号色 > 离线暗灰
    const bool thermal_alert = telemetry_hot(&snap);
    const bool ai_attn = !thermal_alert && ai_store_has_attention();
    const bool bar_pulse = thermal_alert || ai_attn;
    if (bar_pulse) {
        s_alert_pulse_phase += dt * (thermal_alert ? 5.0f : 3.6f);
        if (s_alert_pulse_phase > 6.2831853f) s_alert_pulse_phase -= 6.2831853f;
        const lv_opa_t opa = (lv_opa_t)(90.0f + 165.0f * (0.5f + 0.5f * sinf(s_alert_pulse_phase)));
        const lv_color_t bar_col = thermal_alert ? UI_COLOR_RED :
                                   (ai.beacon_state == AI_STATE_READY ? lv_color_hex(0x22C55E) : lv_color_hex(0xF59E0B));
        ui_set_bg_color_if_changed(s_top_accent_bar, bar_col);
        lv_obj_set_style_bg_opa(s_top_accent_bar, opa, 0);
    } else {
        s_alert_pulse_phase = 0.0f;
        if (lv_obj_get_style_bg_opa(s_top_accent_bar, 0) != LV_OPA_COVER) {
            lv_obj_set_style_bg_opa(s_top_accent_bar, LV_OPA_COVER, 0);
        }
        ui_set_bg_color_if_changed(s_top_accent_bar,
                                   (snap.mode == TELEMETRY_MODE_LIVE) ? s_accent_col : UI_COLOR_RULE);
    }

    // The active page always consumes the model. Cached neighbors catch up
    // on landing, without advancing their label/geometry caches offscreen.
    const bool sync_bg = cfg_changed || snap.hist_version != s_last_bg_sync_ver;
    if (sync_bg) s_last_bg_sync_ver = snap.hist_version;
    scenes_refresh(&snap, &ai, s_cur_mode, sync_bg, swipe_frozen);

    set_cadence(timer, next_ui_period(&snap, bar_pulse));

    // 空闲时分段预热，触摸优先。
    swipe_prewarm(now);

    // 5. 每 10 分钟执行 ±1px 无感防液晶残影微移
    if (now - s_last_shift_us >= PIXEL_SHIFT_PERIOD) {
        s_last_shift_us = now;
        swipe_shift();
    }
}

esp_err_t ui_manager_init(lv_display_t *disp, const device_preferences_t *prefs)
{
    ESP_RETURN_ON_FALSE(disp != NULL, ESP_ERR_INVALID_ARG, TAG, "disp 为空");
    ESP_RETURN_ON_FALSE(bsp_lvgl_lock(0), ESP_FAIL, TAG, "获取 LVGL 锁失败");

    const uint8_t init_mode = prefs->mode;
    ui_theme_set_light(prefs->light);
    telemetry_store_set_theme(prefs->accent, prefs->cpu_alert, prefs->gpu_alert);
    s_accent_col = ui_accent_color(prefs->accent);
    s_active_face = prefs->face;
    s_rot180 = prefs->rotated;
    s_brightness = prefs->brightness;
    s_preferred_mode = s_cur_mode = init_mode;
    s_gal_slot = (prefs->gal_slot < GALLERY_MAX_SLOTS || prefs->gal_slot == GALLERY_CLIP_SLOT)
                     ? prefs->gal_slot
                     : GALLERY_CLOCK_SLOT;
    s_scr = lv_display_get_screen_active(disp);
    lv_obj_set_style_bg_color(s_scr, UI_COLOR_BG, 0);
    lv_obj_set_style_bg_opa(s_scr, LV_OPA_COVER, 0);
    lv_obj_clear_flag(s_scr, LV_OBJ_FLAG_SCROLLABLE);

    // 1. 全屏无顶栏 5 模态横向滑动容器（440x1844 + 滑动快照加速）
    s_tileview = lv_tileview_create(s_scr);
    lv_obj_set_size(s_tileview, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_pos(s_tileview, 0, UI_HEADER_H);
    lv_obj_set_style_bg_color(s_tileview, UI_COLOR_BG, 0);
    lv_obj_set_style_bg_opa(s_tileview, LV_OPA_COVER, 0);
    lv_obj_set_scrollbar_mode(s_tileview, LV_SCROLLBAR_MODE_OFF);
    // 关闭边界弹性减速：既消除 01 MON / 05 TKN 起滑首帧被 LVGL 除以 4 的阻滞，又防止越界负滚动
    lv_obj_clear_flag(s_tileview, LV_OBJ_FLAG_SCROLL_ELASTIC);
    lv_obj_add_event_cb(s_tileview, on_tile_changed, LV_EVENT_VALUE_CHANGED, NULL);
    // 全部 5 页均开放双向水平滚动，避免 01 MON / 05 TKN 滑到一半想往回拖时被单向 dir 锁死
    for (uint8_t i = 0; i < UI_MODE_COUNT; i++) {
        s_tiles[i] = lv_tileview_add_tile(s_tileview, i, 0, LV_DIR_HOR);
    }

    populate_all_modes();
    if (s_gal_slot != GALLERY_CLOCK_SLOT) {
        mode_gallery_show_slot(s_gal_slot);
    }

    // 2. 顶部 2px 极简状态光带
    s_top_accent_bar = lv_obj_create(s_scr);
    lv_obj_set_size(s_top_accent_bar, UI_SCREEN_W, UI_ACCENT_H);
    lv_obj_set_pos(s_top_accent_bar, 0, 0);
    lv_obj_set_style_bg_color(s_top_accent_bar, s_accent_col, 0);
    lv_obj_set_style_bg_opa(s_top_accent_bar, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(s_top_accent_bar, 0, 0);
    lv_obj_set_style_radius(s_top_accent_bar, 0, 0);
    lv_obj_clear_flag(s_top_accent_bar, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_SCROLLABLE);

    // 3. 底部 5-Mode Dock（MON / AUD / GAL / AI / TKN）
    ui_dock_create(&s_dock, s_scr, s_mode_labels, on_nav_btn_clicked);

    // 4. 全屏 USB OTA 升级进度浮层
    create_ota_overlay(s_scr);
    swipe_bind(disp, s_scr, s_tileview, s_tile_content, s_top_accent_bar, s_dock.root, s_ota_overlay,
               &s_cur_mode, on_swipe_landing);

    telemetry_snapshot_t init_snap = {0};
    telemetry_store_get_snapshot(&init_snap);
    ai_snapshot_t init_ai = {0};
    ai_store_get_snapshot(&init_ai);
    scenes_refresh(&init_snap, &init_ai, s_cur_mode, true, NULL);
    s_last_bg_sync_ver = init_snap.hist_version;
    s_last_config_ver = init_snap.config_version;

    jump_to_mode(init_mode, LV_ANIM_OFF, false);

    s_last_tick_us = esp_timer_get_time();
    s_last_shift_us = s_last_tick_us;
    lv_timer_t *ui_timer = lv_timer_create(ui_tick_timer_cb, UI_FRAME_MS, NULL);
    if (ui_timer == NULL) {
        bsp_lvgl_unlock();
        return ESP_ERR_NO_MEM;
    }

    bsp_lvgl_bind_ui_timer(ui_timer);
    bsp_lvgl_unlock();
    return ESP_OK;
}

void ui_manager_request_face(uint8_t face_idx)
{
    if (face_idx < UI_WATCHFACE_COUNT) {
        atomic_store(&s_req_face, (int)face_idx);
        bsp_lvgl_wake(BSP_LVGL_EVT_USER);
    }
}

void ui_manager_request_scene(uint32_t seq, uint8_t preferred, uint8_t mode, uint8_t face, bool dim)
{
    portENTER_CRITICAL(&s_scene_lock);
    s_request = (scene_request_t){seq, preferred, mode, face, dim};
    portEXIT_CRITICAL(&s_scene_lock);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_request_mode(uint8_t mode_idx)
{
    if (mode_idx < UI_MODE_COUNT) {
        atomic_store(&s_req_mode, (int)mode_idx);
        bsp_lvgl_wake(BSP_LVGL_EVT_USER);
    }
}

void ui_manager_request_brightness(uint8_t percent)
{
    if (percent <= 100) {
        atomic_store(&s_req_bl, (int)percent);
        bsp_lvgl_wake(BSP_LVGL_EVT_USER);
    }
}

void ui_manager_notify_theme_changed(void)
{
    atomic_store(&s_req_theme_save, true);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_request_sleep(bool sleep)
{
    atomic_store(&s_req_sleep, sleep ? 1 : 0);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_request_rot180(bool rot180)
{
    atomic_store(&s_req_rot180, rot180 ? 1 : 0);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_request_light_theme(bool light)
{
    atomic_store(&s_req_light, light ? 1 : 0);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_request_touch_lock(bool locked)
{
    atomic_store(&s_req_lock, locked ? 1 : 0);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_set_ota_progress(bool active, uint8_t pct, const char *status_text)
{
    portENTER_CRITICAL(&s_ota_ui_lock);
    const bool notify = !s_ota_ui_dirty;
    s_ota_ui_active = active;
    s_ota_ui_pct = pct > 100 ? 100 : pct;
    if (status_text != NULL) {
        strncpy(s_ota_ui_text, status_text, sizeof(s_ota_ui_text) - 1);
        s_ota_ui_text[sizeof(s_ota_ui_text) - 1] = '\0';
    } else {
        s_ota_ui_text[0] = '\0';
    }
    s_ota_ui_dirty = true;
    portEXIT_CRITICAL(&s_ota_ui_lock);
    if (notify) bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_notify_poster_uploaded(uint8_t slot)
{
    if (slot < GALLERY_MAX_SLOTS || slot == GALLERY_CLIP_SLOT || slot == GALLERY_CLOCK_SLOT) {
        atomic_store(&s_req_gal_slot, (int)slot);
        bsp_lvgl_wake(BSP_LVGL_EVT_USER);
    }
}

void ui_manager_notify_live_rx(void)
{
    atomic_store(&s_req_live_wake, true);
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void ui_manager_get_perf(ui_manager_perf_t *out)
{
    swipe_get_perf(out);
}
