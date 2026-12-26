// Owns the snapshot buffers. Only the UI task may write or present them.
#include "swipe.h"
#include "ui_snapshot.h"
#include "ui_theme.h"
#include "motion.h"
#include "bsp_display.h"
#include "widgets/ui_dock.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "esp_heap_caps.h"
#include "freertos/FreeRTOS.h"
#include <stdatomic.h>
#include <stdlib.h>

#define UI_MODE_COUNT UI_DOCK_COUNT
static const char *TAG = "swipe";
static lv_display_t *s_disp;
static lv_obj_t *s_scr, *s_tileview, *s_top_accent_bar, *s_dock_root, *s_ota_overlay;
static bool s_fullscreen;
static lv_obj_t **s_tile_content;
static const uint8_t *active_scene;
static void (*on_landing)(uint8_t, bool);
static _Atomic uint8_t s_shift_step;

// 滑动期三槽常驻整页 RGB888 快照缓存（左邻/当前/右邻，配合空闲预热 + PPA 硬件直出）
#define SNAP_SLOTS             3
#define SNAP_STRIDE            ((uint32_t)UI_SCREEN_W * 3U)
#define SNAP_BYTES             ((size_t)SNAP_STRIDE * (size_t)UI_CONTENT_H)
#define SNAP_CAPACITY          ((SNAP_BYTES + 127U) & ~(size_t)127U)
#define SNAP_PREWARM_IDLE_US   120000LL
#define SNAP_PREWARM_STEP_US   180000LL
#define SNAP_BAND_ROWS         128
static const int8_t dx_tbl[8] = {0, 1, 1, 0, -1, -1, -1, 0};
static const int8_t dy_tbl[8] = {0, 0, 1, 1, 1, 0, -1, -1};
static int s_warm_slot = -1;
static uint8_t s_warm_tile;
static int32_t s_warm_row;
static uint32_t s_checked_tiles;
static lv_timer_t *s_warm_timer;
static uint8_t *s_snap_mem[SNAP_SLOTS] = {0};
static lv_draw_buf_t s_snap_dbuf[SNAP_SLOTS] = {0};
static _Atomic int8_t s_snap_owner[SNAP_SLOTS] = { -1, -1, -1 };
static atomic_bool s_snap_stale[SNAP_SLOTS] = { false, false, false };
static uint8_t s_snap_shift[SNAP_SLOTS];
static lv_area_t s_snap_damage[SNAP_SLOTS];
static bool s_snap_pending[SNAP_SLOTS];
static int64_t s_snap_ts_us[SNAP_SLOTS] = { 0, 0, 0 };
static bool s_scrolling = false;
static bool s_instant_jump;
static int64_t s_scroll_idle_since_us = 0;
static int64_t s_last_scroll_end_us = 0;
static int64_t s_last_prewarm_us = 0;

static portMUX_TYPE s_perf_lock = portMUX_INITIALIZER_UNLOCKED;
static uint32_t s_perf_last_enter_us = 0;
static uint32_t s_perf_last_snap_us = 0;
static uint32_t s_perf_last_land_us = 0;
static uint32_t s_perf_prewarm_hits = 0;
static uint32_t s_perf_sync_misses = 0;

// During a drag the compositor owns the content rows, LVGL owns the dock.
static void sync_bars(void)
{
    if (!s_dock_root || !s_top_accent_bar) return;
    const bool hide = s_fullscreen && !s_scrolling;
    if (hide && s_shift_step != 0) {
        s_shift_step = 0;
        lv_obj_set_pos(s_tileview, 0, UI_HEADER_H);
    }
    if (lv_obj_has_flag(s_dock_root, LV_OBJ_FLAG_HIDDEN) == hide) return;
    lv_obj_set_flag(s_dock_root, LV_OBJ_FLAG_HIDDEN, hide);
    lv_obj_set_flag(s_top_accent_bar, LV_OBJ_FLAG_HIDDEN, hide);
}

void swipe_set_fullscreen(bool fullscreen)
{
    s_fullscreen = fullscreen;
    sync_bars();
}

static bool snap_cache_ready(void)
{
    return s_snap_mem[0] != NULL && s_snap_mem[1] != NULL;
}

static void cancel_prewarm(void)
{
    s_warm_slot = -1;
    if (s_warm_timer) lv_timer_pause(s_warm_timer);
}

void swipe_invalidate(int tile_idx, bool drop_owner)
{
    if (tile_idx < 0 || tile_idx == s_warm_tile) cancel_prewarm();
    for (int k = 0; k < SNAP_SLOTS; k++) {
        if (tile_idx < 0 || s_snap_owner[k] == (int8_t)tile_idx) {
            if (drop_owner) {
                s_snap_owner[k] = -1;
                s_snap_shift[k] = 0;
                s_snap_ts_us[k] = 0;
            }
            s_snap_stale[k] = true;
        }
    }
}

static int find_tile_snapshot_slot(uint8_t tile_idx)
{
    for (int k = 0; k < SNAP_SLOTS; k++) {
        if (s_snap_owner[k] == (int8_t)tile_idx && s_snap_mem[k] != NULL) {
            return k;
        }
    }
    return -1;
}

static int pick_evict_slot(int keep_a, int keep_b)
{
    for (int k = 0; k < SNAP_SLOTS; k++) {
        if (s_snap_mem[k] != NULL && s_snap_owner[k] < 0) {
            return k;
        }
    }
    int best = -1;
    int best_dist = -1;
    int64_t best_ts = INT64_MAX;
    for (int k = 0; k < SNAP_SLOTS; k++) {
        if (s_snap_mem[k] == NULL) continue;
        const int owner = (int)s_snap_owner[k];
        if (owner == keep_a || owner == keep_b) continue;
        int dist = owner - (int)(*active_scene);
        if (dist < 0) dist = -dist;
        if (best < 0 || dist > best_dist || (dist == best_dist && s_snap_ts_us[k] < best_ts)) {
            best = k;
            best_dist = dist;
            best_ts = s_snap_ts_us[k];
        }
    }
    if (best >= 0) return best;
    return (s_snap_owner[0] == keep_a && s_snap_mem[1] != NULL) ? 1 : 0;
}

static void init_scroll_snapshots(void)
{
    for (int i = 0; i < SNAP_SLOTS; i++) {
        if (s_snap_mem[i] == NULL) {
            s_snap_mem[i] = (uint8_t *)heap_caps_aligned_alloc(
                128, SNAP_CAPACITY, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
            if (s_snap_mem[i] != NULL) {
                lv_draw_buf_init(&s_snap_dbuf[i], UI_SCREEN_W, UI_CONTENT_H,
                                 LV_COLOR_FORMAT_RGB888, SNAP_STRIDE,
                                 s_snap_mem[i], (uint32_t)SNAP_BYTES);
                lv_draw_buf_set_flag(&s_snap_dbuf[i], LV_IMAGE_FLAGS_MODIFIABLE);
            } else {
                ESP_LOGW(TAG, "滑动快照缓冲[%d] 申请失败，将自动回退实时渲染", i);
            }
        }
        s_snap_owner[i] = -1;
        s_snap_stale[i] = false;
        s_snap_shift[i] = 0;
        s_snap_ts_us[i] = 0;
    }
}

static void exit_scroll_snapshot_mode_ex(bool allow_seamless)
{
    if (!s_scrolling) return;
    const int64_t t0 = esp_timer_get_time();

    bool seamless_ok = false;
    int landed_tile = (int)(*active_scene);
    int landed_slot = -1;
    if (allow_seamless && s_disp != NULL && s_tileview != NULL) {
        const int32_t sx = lv_obj_get_scroll_x(s_tileview);
        if (sx >= 0 && (sx % UI_SCREEN_W) == 0) {
            const int idx = (int)(sx / UI_SCREEN_W);
            if (idx >= 0 && idx < (int)UI_MODE_COUNT) {
                landed_tile = idx;
                landed_slot = find_tile_snapshot_slot((uint8_t)idx);
                if (landed_slot >= 0 && s_snap_stale[landed_slot]) landed_slot = -1;
            }
        }
    }

    if (landed_slot >= 0) {
        const esp_err_t r = bsp_display_finish_swipe_seamless(
            s_snap_mem[landed_slot], SNAP_CAPACITY,
            UI_HEADER_H, UI_CONTENT_H, LV_MAX(0, UI_ACCENT_H - UI_HEADER_H));
        if (r == ESP_OK) {
            seamless_ok = true;
            s_shift_step = s_snap_shift[landed_slot];
            ui_snapshot_reveal(s_tileview, s_tile_content, UI_MODE_COUNT,
                               dx_tbl[s_shift_step], UI_HEADER_H + dy_tbl[s_shift_step]);
            if (s_snap_pending[landed_slot]) {
                lv_obj_invalidate_area(s_scr, &s_snap_damage[landed_slot]);
            }
            // 光带保证静态页面也能发出首次提交。
            if (s_top_accent_bar != NULL) {
                lv_obj_invalidate(s_top_accent_bar);
            }
            // 仅将当前落位页标旧（恢复实时刷新），保留原页快照实现连续反向瞬滑零卡顿
            s_snap_stale[landed_slot] = true;
        }
    }

    if (!seamless_ok) {
        bsp_display_clear_swipe_frame();
        for (uint8_t i = 0; i < UI_MODE_COUNT; i++) {
            if (s_tile_content[i] != NULL) {
                lv_obj_clear_flag(s_tile_content[i], LV_OBJ_FLAG_HIDDEN);
            }
        }
        swipe_invalidate(-1, !allow_seamless);
        if (s_scr != NULL) lv_obj_invalidate(s_scr);
    }

    const int64_t now = esp_timer_get_time();
    s_scrolling = false;
    s_scroll_idle_since_us = 0;
    s_last_scroll_end_us = now;
    motion_reset();
    portENTER_CRITICAL(&s_perf_lock);
    s_perf_last_land_us = (uint32_t)(now - t0);
    portEXIT_CRITICAL(&s_perf_lock);
    if (seamless_ok && landed_tile != (int)(*active_scene)) {
        on_landing((uint8_t)landed_tile, false);
    }
    sync_bars();
    bsp_lvgl_wake(BSP_LVGL_EVT_USER);
}

void swipe_cancel(void)
{
    exit_scroll_snapshot_mode_ex(false);
}

static const uint8_t *capture_tile_into_slot(int slot, uint8_t tile_idx,
                                             bool allow_fast_lv_copy)
{
    if (slot < 0 || slot >= SNAP_SLOTS || s_snap_mem[slot] == NULL ||
        tile_idx >= UI_MODE_COUNT || s_tile_content[tile_idx] == NULL) {
        return NULL;
    }

    const int64_t t0 = esp_timer_get_time();
    bool captured = false;
    bool used_fast_ppa = false;

    // 取消 s_shift_step == 0 限制：所有 8 种防烧屏微移状态下均走 PPA 快速抓取
    if (allow_fast_lv_copy && tile_idx == (*active_scene) && s_tileview != NULL &&
        lv_obj_get_scroll_x(s_tileview) == (int32_t)tile_idx * UI_SCREEN_W) {
        captured = (bsp_display_capture_lv_region(s_snap_mem[slot], SNAP_CAPACITY,
                                                  UI_HEADER_H, UI_CONTENT_H) == ESP_OK);
        if (captured) {
            used_fast_ppa = true;
        }
    }

    if (!captured) {
        const bool was_hidden = lv_obj_has_flag(s_tile_content[tile_idx], LV_OBJ_FLAG_HIDDEN);
        if (was_hidden && s_disp != NULL) {
            lv_display_enable_invalidation(s_disp, false);
            lv_obj_clear_flag(s_tile_content[tile_idx], LV_OBJ_FLAG_HIDDEN);
            lv_display_enable_invalidation(s_disp, true);
        } else if (was_hidden) {
            lv_obj_clear_flag(s_tile_content[tile_idx], LV_OBJ_FLAG_HIDDEN);
        }
        captured = ui_snapshot_band(s_tile_content[tile_idx], &s_snap_dbuf[slot], 0, UI_CONTENT_H);
        if ((was_hidden || s_scrolling) && s_disp != NULL) {
            lv_display_enable_invalidation(s_disp, false);
            lv_obj_add_flag(s_tile_content[tile_idx], LV_OBJ_FLAG_HIDDEN);
            lv_display_enable_invalidation(s_disp, true);
        } else if (was_hidden || s_scrolling) {
            lv_obj_add_flag(s_tile_content[tile_idx], LV_OBJ_FLAG_HIDDEN);
        }
    }

    if (!captured) {
        s_snap_owner[slot] = -1;
        s_snap_stale[slot] = true;
        s_snap_shift[slot] = 0;
        return NULL;
    }

    const int64_t now = esp_timer_get_time();
    // ESP-IDF PPA SRM 提交时已对输入行做 C2M，无需再次回写整个快照。
    s_snap_owner[slot] = (int8_t)tile_idx;
    s_snap_stale[slot] = false;
    s_snap_shift[slot] = used_fast_ppa ? s_shift_step : 0;
    s_snap_pending[slot] = used_fast_ppa && ui_snapshot_damage(s_disp,
        LV_MAX(UI_HEADER_H, UI_ACCENT_H), UI_HEADER_H + UI_CONTENT_H, &s_snap_damage[slot]);
    s_snap_ts_us[slot] = now;

    portENTER_CRITICAL(&s_perf_lock);
    s_perf_last_snap_us = (uint32_t)(now - t0);
    portEXIT_CRITICAL(&s_perf_lock);
    return s_snap_mem[slot];
}

static const uint8_t *ensure_tile_snapshot(uint8_t tile_idx, int keep_other_tile,
                                           bool allow_fast_lv_copy, bool force_refresh)
{
    if (tile_idx >= UI_MODE_COUNT ||
        s_tile_content[tile_idx] == NULL ||
        !snap_cache_ready()) {
        return NULL;
    }

    int slot = find_tile_snapshot_slot(tile_idx);
    const bool hit = slot >= 0 && !force_refresh && !s_snap_stale[slot];
    const uint32_t bit = 1U << tile_idx;
    if (!force_refresh && !(s_checked_tiles & bit)) {
        s_checked_tiles |= bit;
        portENTER_CRITICAL(&s_perf_lock);
        if (hit) s_perf_prewarm_hits++;
        else s_perf_sync_misses++;
        portEXIT_CRITICAL(&s_perf_lock);
    }
    if (hit) return s_snap_mem[slot];

    if (slot < 0) {
        slot = pick_evict_slot(keep_other_tile, (int)(*active_scene));
    }
    return capture_tile_into_slot(slot, tile_idx, allow_fast_lv_copy);
}

// A cached image and its offscreen LVGL tree form one revision. Freeze
// both until landing, then let the active page apply the latest model once.
// This preserves the widget diff against the pixels actually restored.
bool swipe_frozen(uint8_t tile)
{
    if (s_warm_slot >= 0 && s_warm_tile == tile) return true;
    const int slot = find_tile_snapshot_slot(tile);
    return slot >= 0 && !s_snap_stale[slot];
}

static bool warm_allowed(void)
{
    if (s_scrolling || bsp_display_is_sleeping() ||
        (s_ota_overlay && !lv_obj_has_flag(s_ota_overlay, LV_OBJ_FLAG_HIDDEN))) return false;
    for (lv_indev_t *in = lv_indev_get_next(NULL); in; in = lv_indev_get_next(in)) {
        if (lv_indev_get_type(in) == LV_INDEV_TYPE_POINTER &&
            lv_indev_get_state(in) == LV_INDEV_STATE_PRESSED) return false;
    }
    return true;
}

static void prewarm_band(lv_timer_t *timer)
{
    (void)timer;
    if (s_warm_slot < 0) return;
    if (!warm_allowed() || abs((int)(*active_scene) - s_warm_tile) != 1) {
        cancel_prewarm();
        return;
    }
    const int slot = s_warm_slot;
    if (!ui_snapshot_band(s_tile_content[s_warm_tile], &s_snap_dbuf[slot],
                          s_warm_row, SNAP_BAND_ROWS)) {
        cancel_prewarm();
        return;
    }
    s_warm_row += SNAP_BAND_ROWS;
    if (s_warm_row < UI_CONTENT_H) return;
    // A partially rendered slot is never visible to the compositor.
    s_snap_owner[slot] = (int8_t)s_warm_tile;
    s_snap_shift[slot] = 0;
    s_snap_pending[slot] = false;
    s_snap_stale[slot] = false;
    s_snap_ts_us[slot] = s_last_prewarm_us = esp_timer_get_time();
    cancel_prewarm();
}

void swipe_prewarm(int64_t now)
{
    if (!s_warm_timer || s_warm_slot >= 0 || !snap_cache_ready() || !s_snap_mem[2] ||
        now - s_last_scroll_end_us < SNAP_PREWARM_IDLE_US ||
        now - s_last_prewarm_us < SNAP_PREWARM_STEP_US || !warm_allowed()) return;
    for (int dir = 1; dir >= -1; dir -= 2) {
        const int nb = (int)(*active_scene) + dir;
        if (nb < 0 || nb >= (int)UI_MODE_COUNT || swipe_frozen(nb)) continue;
        int slot = find_tile_snapshot_slot(nb);
        if (slot < 0) slot = pick_evict_slot((*active_scene), (int)(*active_scene) - dir);
        if (slot < 0) return;
        s_snap_owner[slot] = -1;
        s_warm_tile = (uint8_t)nb;
        s_warm_slot = slot;
        s_warm_row = 0;
        s_last_prewarm_us = now;
        lv_timer_resume(s_warm_timer);
        break;
    }
}

static void present_swipe(const uint8_t *left, const uint8_t *right, int32_t split)
{
    bsp_display_set_swipe_frame(left, right, split, UI_HEADER_H, UI_CONTENT_H,
                                LV_MAX(0, UI_ACCENT_H - UI_HEADER_H));
}

static void enter_scroll_hw_mode(void)
{
    if (s_instant_jump || s_scrolling || !snap_cache_ready() ||
        bsp_display_is_sleeping() || (s_ota_overlay && !lv_obj_has_flag(s_ota_overlay, LV_OBJ_FLAG_HIDDEN))) {
        return;
    }
    const int64_t t0 = esp_timer_get_time();
    s_scroll_idle_since_us = 0;
    motion_reset();

    cancel_prewarm();
    s_checked_tiles = 1U << (*active_scene);
    bsp_display_mark_swipe_start(t0);
    // 当前页总以 PPA 从实时画布抓取，保证起滑首帧所见即所得
    const uint8_t *cur_buf = ensure_tile_snapshot((*active_scene), -1, true, true);
    if (cur_buf == NULL) return;
    s_scrolling = true;
    sync_bars();
    // 先接管失效区域，再在禁用失效下隐藏实时控件，避免清空整块画布。
    present_swipe(cur_buf, cur_buf, 0);
    if (s_disp != NULL) {
        lv_display_enable_invalidation(s_disp, false);
    }
    for (uint8_t i = 0; i < UI_MODE_COUNT; i++) {
        if (s_tile_content[i] != NULL) {
            lv_obj_add_flag(s_tile_content[i], LV_OBJ_FLAG_HIDDEN);
        }
    }
    if (s_disp != NULL) {
        lv_display_enable_invalidation(s_disp, true);
    }
    portENTER_CRITICAL(&s_perf_lock);
    s_perf_last_enter_us = (uint32_t)(esp_timer_get_time() - t0);
    portEXIT_CRITICAL(&s_perf_lock);
}

static void on_tileview_scroll_begin(lv_event_t *e)
{
    lv_anim_t *a = (lv_anim_t *)lv_event_get_param(e);
    enter_scroll_hw_mode();
    if (a != NULL && !s_instant_jump) {
        motion_configure(a, esp_timer_get_time());
    }
}

static void on_tileview_scroll(lv_event_t *e)
{
    (void)e;
    if (!s_scrolling) {
        enter_scroll_hw_mode();
        if (!s_scrolling) {
            return;
        }
    }

    int32_t sx = lv_obj_get_scroll_x(s_tileview);
    const int32_t max_x = (int32_t)(UI_MODE_COUNT - 1U) * UI_SCREEN_W;
    if (sx < 0) sx = 0;
    if (sx > max_x) sx = max_x;

    // 仅在手指实时拖动期间采集轨迹速度（供松手瞬间临界阻尼弹簧无缝继承初速度）
    lv_indev_t *in = lv_indev_active();
    if (in != NULL && lv_indev_get_state(in) == LV_INDEV_STATE_PRESSED) {
        motion_sample(esp_timer_get_time(), -sx);
    }

    int32_t t0 = sx / UI_SCREEN_W;
    int32_t split_x = sx % UI_SCREEN_W;
    int32_t t1 = (split_x > 0 && t0 + 1 < (int32_t)UI_MODE_COUNT) ? (t0 + 1) : t0;

    const uint8_t *left_buf = ensure_tile_snapshot((uint8_t)t0, (int)t1, false, false);
    const uint8_t *right_buf = (t1 != t0) ? ensure_tile_snapshot((uint8_t)t1, (int)t0, false, false) : left_buf;
    if (left_buf != NULL && right_buf != NULL) {
        present_swipe(left_buf, right_buf, split_x);
        lv_obj_invalidate(s_top_accent_bar);
    } else {
        // 槽位可能已被覆盖。禁止继续引用旧快照。
        exit_scroll_snapshot_mode_ex(false);
    }
}

static void on_tileview_scroll_end(lv_event_t *e)
{
    (void)e;
    // 1. 滑行中途若手指再次按住接管，不得退出硬件滑动模式
    lv_indev_t *in = lv_indev_active();
    if (in != NULL && lv_indev_get_state(in) == LV_INDEV_STATE_PRESSED) {
        return;
    }
    // 2. 手指抬起瞬间，LVGL 在刚启动翻页/回弹动画 scroll_x_anim 后会先发一次
    //    “手势输入结束”的 SCROLL_END（此时 scroll_end.x != scroll_x）；
    //    必须继续保持 PPA 硬件直出，直到动画真正跑完落位的第二次 SCROLL_END 再无缝落地！
    if (s_tileview != NULL) {
        lv_point_t end = {0};
        lv_obj_get_scroll_end(s_tileview, &end);
        if (end.x != lv_obj_get_scroll_x(s_tileview)) {
            return;
        }
    }
    exit_scroll_snapshot_mode_ex(true);
}

void swipe_jump(uint8_t mode_idx, lv_anim_enable_t anim)
{
    cancel_prewarm();
    const int diff = (int)mode_idx - (int)(*active_scene);
    const int abs_diff = (diff < 0) ? -diff : diff;

    if (anim == LV_ANIM_ON && abs_diff == 1) {
        // 相邻模态提前准备双页快照，优先命中空闲预热缓存
        enter_scroll_hw_mode();
        if (s_scrolling) {
            const uint8_t left_t = (mode_idx < (*active_scene)) ? mode_idx : (*active_scene);
            const uint8_t right_t = (mode_idx < (*active_scene)) ? (*active_scene) : mode_idx;
            const uint8_t *lb = ensure_tile_snapshot(left_t, (int)right_t, false, false);
            const uint8_t *rb = ensure_tile_snapshot(right_t, (int)left_t, false, false);
            if (lb != NULL && rb != NULL) {
                const int32_t init_split = (mode_idx < (*active_scene)) ? (UI_SCREEN_W - 1) : 0;
                present_swipe(lb, rb, init_split);
            } else {
                exit_scroll_snapshot_mode_ex(false);
            }
        }
        lv_tileview_set_tile_by_index(s_tileview, mode_idx, 0, LV_ANIM_ON);
    } else {
        // 跨多页或瞬切直接落位，不拖着中间无关页横穿整屏
        exit_scroll_snapshot_mode_ex(false);
        swipe_invalidate(mode_idx, false);
        s_instant_jump = true;
        lv_tileview_set_tile_by_index(s_tileview, mode_idx, 0, LV_ANIM_OFF);
        s_instant_jump = false;
    }
}

void swipe_get_perf(ui_manager_perf_t *out)
{
    if (out == NULL) return;
    uint8_t ready = 0;
    for (int k = 0; k < SNAP_SLOTS; k++) {
        if (s_snap_owner[k] >= 0 && !s_snap_stale[k]) {
            ready++;
        }
    }
    portENTER_CRITICAL(&s_perf_lock);
    out->last_enter_us = s_perf_last_enter_us;
    out->last_snap_us = s_perf_last_snap_us;
    out->last_land_us = s_perf_last_land_us;
    out->prewarm_hits = s_perf_prewarm_hits;
    out->sync_misses = s_perf_sync_misses;
    out->shift_step = s_shift_step;
    out->slots_ready = ready;
    portEXIT_CRITICAL(&s_perf_lock);
}

bool swipe_poll(int64_t now)
{
    if (s_scrolling) {
        if (s_tileview != NULL && !lv_obj_is_scrolling(s_tileview)) {
            if (s_scroll_idle_since_us == 0) {
                s_scroll_idle_since_us = now;
            } else if (now - s_scroll_idle_since_us >= 150000LL) {
                exit_scroll_snapshot_mode_ex(true);
            }
        } else {
            s_scroll_idle_since_us = 0;
        }
    }
    return s_scrolling;
}

void swipe_shift(void)
{
    if (s_fullscreen) return;
    s_shift_step = (uint8_t)((s_shift_step + 1U) & 7U);
    lv_obj_set_pos(s_tileview, dx_tbl[s_shift_step], UI_HEADER_H + dy_tbl[s_shift_step]);
    swipe_invalidate((int)(*active_scene), false);
}

bool swipe_active(void) { return s_scrolling; }

void swipe_bind(lv_display_t *disp, lv_obj_t *scr, lv_obj_t *tiles, lv_obj_t **content,
                lv_obj_t *accent, lv_obj_t *dock, lv_obj_t *overlay, const uint8_t *active,
                void (*landing)(uint8_t, bool))
{
    s_disp = disp;
    s_scr = scr;
    s_tileview = tiles;
    s_tile_content = content;
    s_top_accent_bar = accent;
    s_dock_root = dock;
    s_ota_overlay = overlay;
    active_scene = active;
    on_landing = landing;
    init_scroll_snapshots();
    lv_obj_add_event_cb(s_tileview, on_tileview_scroll_begin, LV_EVENT_SCROLL_BEGIN, NULL);
    lv_obj_add_event_cb(s_tileview, on_tileview_scroll, LV_EVENT_SCROLL, NULL);
    lv_obj_add_event_cb(s_tileview, on_tileview_scroll_end, LV_EVENT_SCROLL_END, NULL);

    s_warm_timer = lv_timer_create(prewarm_band, 16, NULL);
    if (s_warm_timer) lv_timer_pause(s_warm_timer);
}
