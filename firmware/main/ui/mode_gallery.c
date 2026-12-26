// -*- coding: utf-8 -*-
// 模态 03「GAL / Mondaine 瑞士铁路模拟时钟 + 巨幅数字同步 + 35mm 徕卡胶片印样画廊 + 动态 GIF 壁纸」
// 纯黑/纯白去卡片化瑞士网格美学：
//   · 01 CHRONOMETER：360x360 Mondaine 瑞士铁路模拟表盘（60 刻度 + 12 粗条时标 + 招牌徕卡红棒棒糖秒针）
//   · 02 DIGITAL SYNC：144px 巨幅 HH:MM + 60 格精准线性秒针游标尺
//   · 03 35MM FILMSTRIP：两排带齿孔的 35mm 徕卡胶片接触印样（01A..10A 直点开大图）+ 动态 MJPEG 壁纸
//   · 04 底部瑞士无边框遥测微条

#include "mode_gallery.h"
#include "widgets/ui_base.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

#include "esp_timer.h"

#define GAL_MX        32
#define GAL_INNER_W   (UI_SCREEN_W - GAL_MX * 2) // 376px
#define CACHE_GRACE_US (30LL * 1000000LL)

typedef struct {
    uint8_t hour;
    uint8_t min;
    uint8_t sec;
    lv_color_t accent;
} dial_draw_state_t;

typedef struct {
    uint8_t sec;
    lv_color_t accent;
} sec_vernier_state_t;

typedef struct {
    lv_obj_t *clock_layer;
    lv_obj_t *idx_lbls[3];
    lv_obj_t *date_lbl;
    lv_obj_t *dial_obj;
    dial_draw_state_t dial_st;
    lv_obj_t *hm_lbl;
    lv_obj_t *ss_lbl;
    lv_obj_t *vernier_obj;
    sec_vernier_state_t vernier_st;
    lv_obj_t *slot_btns[GALLERY_MAX_SLOTS];
    lv_obj_t *slot_lbls[GALLERY_MAX_SLOTS];
    lv_obj_t *slot_leds[GALLERY_MAX_SLOTS];
    lv_obj_t *slot_count_lbl;
    lv_obj_t *hint_lbl;
    lv_obj_t *foot_cpu;
    lv_obj_t *foot_gpu;
    lv_obj_t *foot_pwr;
    lv_obj_t *foot_w_unit;

    lv_obj_t *poster_layer;
    lv_obj_t *poster_img;

    lv_obj_t *toggle_btn;
    lv_obj_t *toggle_lbl;

    uint32_t last_cfg_ver;
    uint32_t last_gal_ver;
    uint8_t last_sec;
} gal_ui_t;

static gal_ui_t s_ui = {0};

static bool s_active;
static bool s_loading;
static bool s_asset_requested;
static int64_t s_unused_since_us;
static bool s_poster_mode = false;
static bool s_clip_mode = false;
static uint8_t s_cur_slot = 0;
static bool s_has_decoded = false;
static lv_image_dsc_t s_img_dsc = {0};
static uint16_t s_clip_frames = 0;
static uint16_t s_clip_fps = 12;
static uint16_t s_clip_cur_frame = 0;
static int64_t s_last_clip_frame_us = 0;

static int find_next_valid_slot(uint16_t mask, uint8_t start_after)
{
    if (mask == 0) return -1;
    for (uint8_t step = 1; step <= GALLERY_MAX_SLOTS; step++) {
        const uint8_t idx = (uint8_t)((start_after + step) % GALLERY_MAX_SLOTS);
        if ((mask & (uint16_t)(1U << idx)) != 0) {
            return (int)idx;
        }
    }
    return -1;
}

// Keep decoded media on its tile so a reverse swipe can preview it immediately.
static void set_viewer_visible(bool show)
{
    const bool visible = !lv_obj_has_flag(s_ui.poster_layer, LV_OBJ_FLAG_HIDDEN);
    if (visible == show) return;
    lv_obj_set_flag(s_ui.poster_layer, LV_OBJ_FLAG_HIDDEN, !show);
    lv_obj_set_flag(s_ui.clock_layer, LV_OBJ_FLAG_HIDDEN, show);
    lv_obj_send_event(lv_obj_get_parent(s_ui.poster_layer), LV_EVENT_VALUE_CHANGED, NULL);
}

static void refresh_view_visibility(void)
{
    if (s_ui.clock_layer == NULL || s_ui.poster_layer == NULL) return;
    gallery_info_t info = {0};
    gallery_store_get_info(&info);

    const bool has_any = (info.slot_count > 0) || info.has_clip;
    const bool show = s_poster_mode && has_any && s_has_decoded;
    set_viewer_visible(show);
    if (!show) {
        char b[28];
        if (info.has_clip && info.slot_count == 0) {
            snprintf(b, sizeof(b), "LIVE CLIP");
        } else if (info.has_clip) {
            snprintf(b, sizeof(b), "LIVE + %u", (unsigned)info.slot_count);
        } else {
            snprintf(b, sizeof(b), "POSTERS (%u)", (unsigned)info.slot_count);
        }
        ui_label_set_text_if_changed(s_ui.toggle_lbl, b);
    }
}

void mode_gallery_set_active(bool active)
{
    s_active = active;
}

bool mode_gallery_fullscreen(void)
{
    return s_active && s_ui.poster_layer && !lv_obj_has_flag(s_ui.poster_layer, LV_OBJ_FLAG_HIDDEN);
}

static bool selected_exists(const gallery_info_t *info)
{
    return s_clip_mode ? info->has_clip : (info->slot_mask & (1U << s_cur_slot)) != 0;
}

// Also runs when the gallery tile is frozen or the panel is sleeping.
void mode_gallery_reclaim(int64_t now_us, bool sleeping)
{
    if (!s_asset_requested) return;
    gallery_info_t info;
    gallery_store_get_info(&info);
    if (!selected_exists(&info)) {
        s_poster_mode = s_clip_mode = false;
    } else if (!sleeping) {
        if (s_active && s_poster_mode) {
            s_unused_since_us = 0;
            return;
        }
        if (!s_unused_since_us) s_unused_since_us = now_us;
        if (now_us - s_unused_since_us < CACHE_GRACE_US) return;
    }
    // Preserve the selection across automatic scenes and sleep. Detach before freeing.
    s_asset_requested = s_loading = s_has_decoded = false;
    s_clip_frames = 0;
    set_viewer_visible(false);
    lv_image_set_src(s_ui.poster_img, NULL);
    s_img_dsc = (lv_image_dsc_t){0};
    gallery_clip_release_ram();
}

static void show_image(void)
{
    // Round up so the last scanline is covered even for legacy 432x1840 uploads.
    const uint32_t w = s_img_dsc.header.w, h = s_img_dsc.header.h;
    if (!w || !h) return;
    const uint32_t sx = (UI_SCREEN_W * LV_SCALE_NONE + w - 1) / w;
    const uint32_t sy = (UI_SCREEN_H * LV_SCALE_NONE + h - 1) / h;
    lv_image_set_src(s_ui.poster_img, &s_img_dsc);
    lv_image_set_pivot(s_ui.poster_img, w / 2, h / 2);
    lv_image_set_scale(s_ui.poster_img, sx > sy ? sx : sy);
    lv_obj_center(s_ui.poster_img);
}

static bool load_slot_into_image(uint8_t slot)
{
    if (!gallery_request(slot)) return false;
    s_unused_since_us = 0;
    s_asset_requested = s_loading = true;
    s_clip_mode = slot == GALLERY_CLIP_SLOT;
    if (!s_clip_mode) s_cur_slot = slot;
    return true;
}

static bool load_clip_into_image(void)
{
    return load_slot_into_image(GALLERY_CLIP_SLOT);
}

static void poll_asset(void)
{
    int result = gallery_take(&s_img_dsc, &s_clip_frames, &s_clip_fps);
    if (!result) return;
    s_loading = false;
    s_has_decoded = result > 0;
    if (s_has_decoded) {
        s_last_clip_frame_us = esp_timer_get_time();
        s_clip_cur_frame = 0;
        show_image();
        lv_obj_invalidate(s_ui.poster_img);
    } else {
        s_clip_mode = s_poster_mode = false;
    }
    refresh_view_visibility();
}

static void on_toggle_view_clicked(lv_event_t *e)
{
    (void)e;
    gallery_info_t info = {0};
    gallery_store_get_info(&info);
    if (!s_poster_mode) {
        if (info.has_clip) {
            if (load_clip_into_image()) s_poster_mode = true;
        } else if (info.slot_count > 0) {
            int target = ((info.slot_mask & (uint16_t)(1U << s_cur_slot)) != 0)
                             ? (int)s_cur_slot
                             : find_next_valid_slot(info.slot_mask, GALLERY_MAX_SLOTS - 1U);
            if (target >= 0 && load_slot_into_image((uint8_t)target)) s_poster_mode = true;
        }
    } else {
        s_poster_mode = false;
    }
    refresh_view_visibility();
}

static void on_slot_tile_clicked(lv_event_t *e)
{
    const uint8_t slot = (uint8_t)(uintptr_t)lv_event_get_user_data(e);
    gallery_info_t info = {0};
    gallery_store_get_info(&info);
    if ((info.slot_mask & (uint16_t)(1U << slot)) == 0) return;
    if (load_slot_into_image(slot)) {
        s_poster_mode = true;
        refresh_view_visibility();
    }
}

// Mondaine 瑞士铁路模拟表盘自绘（60 刻度 + 12 粗条时标 + 时分针 + 标志性红棒棒糖秒针）
static void on_dial_draw(lv_event_t *e)
{
    lv_obj_t *obj = lv_event_get_target(e);
    dial_draw_state_t *st = (dial_draw_state_t *)lv_event_get_user_data(e);
    lv_layer_t *layer = lv_event_get_layer(e);

    lv_area_t c;
    lv_obj_get_coords(obj, &c);
    const float cx = (float)(c.x1 + c.x2) * 0.5f;
    const float cy = (float)(c.y1 + c.y2) * 0.5f;
    const float dr = 176.0f;

    lv_draw_arc_dsc_t ad;
    lv_draw_arc_dsc_init(&ad);
    ad.center.x = (int32_t)lroundf(cx);
    ad.center.y = (int32_t)lroundf(cy);
    ad.start_angle = 0;
    ad.end_angle = 360;
    ad.width = 2;
    ad.color = UI_COLOR_RULE;
    ad.radius = (uint16_t)dr;
    lv_draw_arc(layer, &ad);

    ad.width = 1;
    ad.color = UI_COLOR_RULE_DIM;
    ad.radius = 142;
    lv_draw_arc(layer, &ad);

    lv_draw_line_dsc_t ld;
    lv_draw_line_dsc_init(&ld);
    ld.round_start = 0;
    ld.round_end = 0;

    for (int i = 0; i < 60; i++) {
        const float ang = ((float)i * 6.2831853f / 60.0f) - 1.5707963f;
        const bool is_hr = (i % 5 == 0);
        const float r_out = dr - 8.0f;
        const float r_in = (i == 0) ? (dr - 34.0f) : (is_hr ? (dr - 28.0f) : (dr - 16.0f));
        ld.width = is_hr ? 4 : 1;
        ld.color = (i == 0) ? st->accent : (is_hr ? UI_COLOR_WHITE : UI_COLOR_MUTED);
        ld.p1.x = cx + cosf(ang) * r_in;
        ld.p1.y = cy + sinf(ang) * r_in;
        ld.p2.x = cx + cosf(ang) * r_out;
        ld.p2.y = cy + sinf(ang) * r_out;
        lv_draw_line(layer, &ld);
    }

    const float h_ang = ((((float)(st->hour % 12)) + (float)st->min / 60.0f) / 12.0f) * 6.2831853f - 1.5707963f;
    const float m_ang = (((float)st->min + (float)st->sec / 60.0f) / 60.0f) * 6.2831853f - 1.5707963f;
    const float s_ang = ((float)st->sec / 60.0f) * 6.2831853f - 1.5707963f;

    // 时针
    ld.width = 7;
    ld.color = UI_COLOR_WHITE;
    ld.p1.x = cx - cosf(h_ang) * 20.0f;
    ld.p1.y = cy - sinf(h_ang) * 20.0f;
    ld.p2.x = cx + cosf(h_ang) * 96.0f;
    ld.p2.y = cy + sinf(h_ang) * 96.0f;
    lv_draw_line(layer, &ld);

    // 分针
    ld.width = 4;
    ld.color = UI_COLOR_WHITE;
    ld.p1.x = cx - cosf(m_ang) * 24.0f;
    ld.p1.y = cy - sinf(m_ang) * 24.0f;
    ld.p2.x = cx + cosf(m_ang) * 142.0f;
    ld.p2.y = cy + sinf(m_ang) * 142.0f;
    lv_draw_line(layer, &ld);

    // Mondaine 标志性红棒棒糖秒针
    ld.width = 2;
    ld.color = st->accent;
    ld.p1.x = cx - cosf(s_ang) * 34.0f;
    ld.p1.y = cy - sinf(s_ang) * 34.0f;
    ld.p2.x = cx + cosf(s_ang) * 134.0f;
    ld.p2.y = cy + sinf(s_ang) * 134.0f;
    lv_draw_line(layer, &ld);

    lv_draw_rect_dsc_t rd;
    lv_draw_rect_dsc_init(&rd);
    rd.radius = LV_RADIUS_CIRCLE;
    rd.bg_opa = LV_OPA_COVER;
    rd.bg_color = st->accent;
    const int32_t lx = (int32_t)lroundf(cx + cosf(s_ang) * 122.0f);
    const int32_t ly = (int32_t)lroundf(cy + sinf(s_ang) * 122.0f);
    lv_area_t lolli = { lx - 9, ly - 9, lx + 9, ly + 9 };
    lv_draw_rect(layer, &rd, &lolli);

    lv_area_t hub = { (int32_t)cx - 6, (int32_t)cy - 6, (int32_t)cx + 6, (int32_t)cy + 6 };
    lv_draw_rect(layer, &rd, &hub);
    rd.bg_color = UI_COLOR_BG;
    lv_area_t pin = { (int32_t)cx - 2, (int32_t)cy - 2, (int32_t)cx + 2, (int32_t)cy + 2 };
    lv_draw_rect(layer, &rd, &pin);
}

static void on_sec_vernier_draw(lv_event_t *e)
{
    lv_obj_t *obj = lv_event_get_target(e);
    sec_vernier_state_t *st = (sec_vernier_state_t *)lv_event_get_user_data(e);
    lv_layer_t *layer = lv_event_get_layer(e);

    lv_area_t coords;
    lv_obj_get_coords(obj, &coords);
    const int32_t x0 = coords.x1;
    const int32_t y_bot = coords.y2;
    const int32_t w = coords.x2 - coords.x1;

    lv_draw_rect_dsc_t rd;
    lv_draw_rect_dsc_init(&rd);
    rd.radius = 0;
    rd.bg_opa = LV_OPA_COVER;

    for (int i = 0; i < 60; i++) {
        const int32_t tx = x0 + (w * i) / 59;
        const bool is_cur = (i == (int)st->sec);
        const bool is_lit = (i <= (int)st->sec);
        const bool major = (i % 5 == 0);
        const int32_t th = is_cur ? 28 : (major ? 18 : 10);
        const int32_t tw = is_cur ? 3 : (major ? 2 : 1);
        rd.bg_color = is_cur ? st->accent : (is_lit ? UI_COLOR_WHITE : UI_COLOR_RULE);
        lv_area_t r = { tx - tw / 2, y_bot - th, tx - tw / 2 + tw - 1, y_bot };
        lv_draw_rect(layer, &rd, &r);
    }
}

// 35mm 胶片上下齿孔轨自绘
static void on_film_sprockets_draw(lv_event_t *e)
{
    lv_obj_t *obj = lv_event_get_target(e);
    lv_layer_t *layer = lv_event_get_layer(e);
    lv_area_t c;
    lv_obj_get_coords(obj, &c);

    lv_draw_rect_dsc_t rd;
    lv_draw_rect_dsc_init(&rd);
    rd.bg_opa = LV_OPA_COVER;
    rd.bg_color = UI_COLOR_RULE;
    lv_area_t top_ln = { c.x1, c.y1, c.x2, c.y1 };
    lv_area_t bot_ln = { c.x1, c.y2, c.x2, c.y2 };
    lv_draw_rect(layer, &rd, &top_ln);
    lv_draw_rect(layer, &rd, &bot_ln);

    rd.radius = 2;
    rd.bg_color = UI_COLOR_TRACK;
    for (int sp = 0; sp < 16; sp++) {
        const int32_t sx = c.x1 + 6 + (sp * 366) / 16;
        lv_area_t h1 = { sx, c.y1 + 7, sx + 9, c.y1 + 13 };
        lv_area_t h2 = { sx, c.y2 - 13, sx + 9, c.y2 - 7 };
        lv_draw_rect(layer, &rd, &h1);
        lv_draw_rect(layer, &rd, &h2);
    }
}

void mode_gallery_create(lv_obj_t *parent)
{
    memset(&s_ui, 0, sizeof(s_ui));
    s_ui.last_cfg_ver = UINT32_MAX;
    s_ui.last_gal_ver = UINT32_MAX;
    s_ui.last_sec = 255;

    lv_obj_set_style_bg_color(parent, UI_COLOR_BG, 0);
    lv_obj_set_style_bg_opa(parent, LV_OPA_COVER, 0);
    lv_obj_set_style_pad_all(parent, 0, 0);
    lv_obj_clear_flag(parent, LV_OBJ_FLAG_SCROLLABLE);

    // ======================== VIEW A: SWISS CHRONOMETER + 35MM FILMSTRIP ========================
    s_ui.clock_layer = lv_obj_create(parent);
    lv_obj_set_pos(s_ui.clock_layer, 0, 0);
    lv_obj_set_size(s_ui.clock_layer, UI_SCREEN_W, UI_CONTENT_H);
    lv_obj_set_style_bg_opa(s_ui.clock_layer, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_ui.clock_layer, 0, 0);
    lv_obj_set_style_pad_all(s_ui.clock_layer, 0, 0);
    lv_obj_clear_flag(s_ui.clock_layer, LV_OBJ_FLAG_SCROLLABLE);

    // 01 CHRONOMETER
    s_ui.idx_lbls[0] = ui_create_label(s_ui.clock_layer, "01", &font_monolith_14, UI_COLOR_RED, 1);
    lv_obj_set_pos(s_ui.idx_lbls[0], GAL_MX, 26);

    lv_obj_t *ch_k = ui_create_label(s_ui.clock_layer, "CHRONOMETER", &font_monolith_14, UI_COLOR_MUTED, 2);
    lv_obj_set_pos(ch_k, GAL_MX + 30, 26);

    s_ui.date_lbl = ui_create_label(s_ui.clock_layer, "WAITING PC SYNC", &font_monolith_14, UI_COLOR_SILVER, 1);
    lv_obj_set_pos(s_ui.date_lbl, GAL_MX, 56);

    s_ui.dial_st.accent = UI_COLOR_RED;
    s_ui.dial_obj = lv_obj_create(s_ui.clock_layer);
    lv_obj_set_pos(s_ui.dial_obj, (UI_SCREEN_W - 364) / 2, 114);
    lv_obj_set_size(s_ui.dial_obj, 364, 364);
    lv_obj_set_style_bg_opa(s_ui.dial_obj, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_ui.dial_obj, 0, 0);
    lv_obj_set_style_pad_all(s_ui.dial_obj, 0, 0);
    lv_obj_clear_flag(s_ui.dial_obj, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(s_ui.dial_obj, on_dial_draw, LV_EVENT_DRAW_POST, &s_ui.dial_st);

    ui_create_hairline(s_ui.clock_layer, GAL_MX, 530, GAL_INNER_W, UI_COLOR_RULE);

    // 02 DIGITAL SYNC + 60-TICK LINEAR VERNIER
    s_ui.idx_lbls[1] = ui_create_label(s_ui.clock_layer, "02", &font_monolith_14, UI_COLOR_RED, 1);
    lv_obj_set_pos(s_ui.idx_lbls[1], GAL_MX, 556);

    lv_obj_t *dg_k = ui_create_label(s_ui.clock_layer, "DIGITAL SYNC // 24H", &font_monolith_14, UI_COLOR_MUTED, 2);
    lv_obj_set_pos(dg_k, GAL_MX + 30, 556);

    s_ui.ss_lbl = ui_create_label(s_ui.clock_layer, ":00", &font_monolith_20, UI_COLOR_RED, 1);
    lv_obj_align(s_ui.ss_lbl, LV_ALIGN_TOP_RIGHT, -GAL_MX, 552);

    s_ui.hm_lbl = ui_create_label(s_ui.clock_layer, "00:00", &font_monolith_144, UI_COLOR_WHITE, 0);
    lv_obj_set_style_text_letter_space(s_ui.hm_lbl, -4, 0);
    lv_obj_align(s_ui.hm_lbl, LV_ALIGN_TOP_MID, 0, 602);

    s_ui.vernier_st.accent = UI_COLOR_RED;
    s_ui.vernier_obj = lv_obj_create(s_ui.clock_layer);
    lv_obj_set_pos(s_ui.vernier_obj, GAL_MX, 796);
    lv_obj_set_size(s_ui.vernier_obj, GAL_INNER_W, 30);
    lv_obj_set_style_bg_opa(s_ui.vernier_obj, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_ui.vernier_obj, 0, 0);
    lv_obj_set_style_pad_all(s_ui.vernier_obj, 0, 0);
    lv_obj_clear_flag(s_ui.vernier_obj, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(s_ui.vernier_obj, on_sec_vernier_draw, LV_EVENT_DRAW_POST, &s_ui.vernier_st);

    static const char *s_lbl[5] = { "00", "15", "30", "45", "59" };
    static const int32_t s_x[5] = { 0, 88, 178, 268, 356 };
    for (int i = 0; i < 5; i++) {
        lv_obj_t *m = ui_create_label(s_ui.clock_layer, s_lbl[i], &font_monolith_14, UI_COLOR_DIM, 1);
        lv_obj_set_pos(m, GAL_MX + s_x[i], 836);
    }

    ui_create_hairline(s_ui.clock_layer, GAL_MX, 886, GAL_INNER_W, UI_COLOR_RULE);

    // 03 35MM LEICA CONTACT-SHEET FILMSTRIP (y: 914..1650)
    s_ui.idx_lbls[2] = ui_create_label(s_ui.clock_layer, "03", &font_monolith_14, UI_COLOR_RED, 1);
    lv_obj_set_pos(s_ui.idx_lbls[2], GAL_MX, 914);

    lv_obj_t *fk = ui_create_label(s_ui.clock_layer, "7MB FLASH // 35MM FILMSTRIP", &font_monolith_14, UI_COLOR_MUTED, 2);
    lv_obj_set_pos(fk, GAL_MX + 30, 914);

    s_ui.slot_count_lbl = ui_create_label(s_ui.clock_layer, "0 / 10", &font_monolith_14, UI_COLOR_SILVER, 2);
    lv_obj_align(s_ui.slot_count_lbl, LV_ALIGN_TOP_RIGHT, -GAL_MX, 914);

    for (uint8_t row = 0; row < 2; row++) {
        const int32_t sy = 972 + (int32_t)row * 294;
        lv_obj_t *strip = lv_obj_create(s_ui.clock_layer);
        lv_obj_set_pos(strip, GAL_MX, sy);
        lv_obj_set_size(strip, GAL_INNER_W, 244);
        lv_obj_set_style_bg_opa(strip, LV_OPA_TRANSP, 0);
        lv_obj_set_style_border_width(strip, 0, 0);
        lv_obj_set_style_pad_all(strip, 0, 0);
        lv_obj_clear_flag(strip, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(strip, on_film_sprockets_draw, LV_EVENT_DRAW_POST, NULL);

        for (uint8_t col = 0; col < 5; col++) {
            const uint8_t idx = (uint8_t)(row * 5U + col);
            lv_obj_t *b = lv_button_create(s_ui.clock_layer);
            lv_obj_set_pos(b, GAL_MX + (int32_t)col * 76, sy + 24);
            lv_obj_set_size(b, 70, 196);
            lv_obj_set_style_radius(b, 0, 0);
            lv_obj_set_style_bg_color(b, UI_COLOR_BG, 0);
            lv_obj_set_style_bg_opa(b, LV_OPA_COVER, 0);
            lv_obj_set_style_bg_color(b, UI_COLOR_SURFACE_HI, LV_STATE_PRESSED);
            lv_obj_set_style_border_width(b, 1, 0);
            lv_obj_set_style_border_color(b, UI_COLOR_RULE, 0);
            lv_obj_set_style_shadow_width(b, 0, 0);
            lv_obj_set_style_pad_all(b, 0, 0);
            lv_obj_add_event_cb(b, on_slot_tile_clicked, LV_EVENT_CLICKED, (void *)(uintptr_t)idx);

            char nbuf[8];
            snprintf(nbuf, sizeof(nbuf), "%02uA", (unsigned)(idx + 1U));
            lv_obj_t *nl = ui_create_label(b, nbuf, &font_monolith_14, UI_COLOR_DIM, 1);
            lv_obj_align(nl, LV_ALIGN_TOP_MID, 0, 16);

            lv_obj_t *plus = ui_create_label(b, "+", &font_monolith_16, UI_COLOR_RULE, 0);
            lv_obj_center(plus);

            lv_obj_t *led = lv_obj_create(b);
            lv_obj_set_size(led, 6, 6);
            lv_obj_align(led, LV_ALIGN_BOTTOM_MID, 0, -18);
            lv_obj_set_style_radius(led, LV_RADIUS_CIRCLE, 0);
            lv_obj_set_style_bg_color(led, UI_COLOR_TRACK, 0);
            lv_obj_set_style_bg_opa(led, LV_OPA_COVER, 0);
            lv_obj_set_style_border_width(led, 0, 0);
            lv_obj_clear_flag(led, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_SCROLLABLE);

            s_ui.slot_btns[idx] = b;
            s_ui.slot_lbls[idx] = nl;
            s_ui.slot_leds[idx] = led;
        }
    }

    s_ui.hint_lbl = ui_create_label(s_ui.clock_layer, "DRAG JPG / PNG / GIF INTO MONOLITH STUDIO",
                                    &font_monolith_14, UI_COLOR_DIM, 1);
    lv_obj_align(s_ui.hint_lbl, LV_ALIGN_TOP_MID, 0, 1594);

    // 04 BORDERLESS SWISS TELEMETRY FOOTER (y: 1680..1800)
    ui_create_hairline(s_ui.clock_layer, GAL_MX, 1680, GAL_INNER_W, UI_COLOR_RULE);
    lv_obj_t *fc_k = ui_create_label(s_ui.clock_layer, "CPU", &font_monolith_14, UI_COLOR_DIM, 2);
    lv_obj_set_pos(fc_k, GAL_MX, 1702);
    s_ui.foot_cpu = ui_create_label(s_ui.clock_layer, "--C", &font_monolith_28, UI_COLOR_WHITE, 0);
    lv_obj_set_pos(s_ui.foot_cpu, GAL_MX, 1728);

    lv_obj_t *v1 = lv_obj_create(s_ui.clock_layer);
    lv_obj_set_pos(v1, GAL_MX + 124, 1706);
    lv_obj_set_size(v1, 1, 56);
    lv_obj_set_style_bg_color(v1, UI_COLOR_RULE_DIM, 0);
    lv_obj_set_style_bg_opa(v1, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(v1, 0, 0);

    lv_obj_t *fg_k = ui_create_label(s_ui.clock_layer, "GPU", &font_monolith_14, UI_COLOR_DIM, 2);
    lv_obj_set_pos(fg_k, GAL_MX + 140, 1702);
    s_ui.foot_gpu = ui_create_label(s_ui.clock_layer, "--C", &font_monolith_28, UI_COLOR_WHITE, 0);
    lv_obj_set_pos(s_ui.foot_gpu, GAL_MX + 140, 1728);

    lv_obj_t *v2 = lv_obj_create(s_ui.clock_layer);
    lv_obj_set_pos(v2, GAL_MX + 258, 1706);
    lv_obj_set_size(v2, 1, 56);
    lv_obj_set_style_bg_color(v2, UI_COLOR_RULE_DIM, 0);
    lv_obj_set_style_bg_opa(v2, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(v2, 0, 0);

    lv_obj_t *fp_k = ui_create_label(s_ui.clock_layer, "PACKAGE", &font_monolith_14, UI_COLOR_DIM, 2);
    lv_obj_set_pos(fp_k, GAL_MX + 274, 1702);
    s_ui.foot_pwr = ui_create_label(s_ui.clock_layer, "---", &font_monolith_28, UI_COLOR_WHITE, 0);
    lv_obj_set_pos(s_ui.foot_pwr, GAL_MX + 274, 1728);
    s_ui.foot_w_unit = ui_create_label(s_ui.clock_layer, "W", &font_monolith_14, UI_COLOR_RED, 0);
    lv_obj_set_pos(s_ui.foot_w_unit, GAL_MX + 344, 1742);

    // ======================== VIEW B: FULL-BLEED POSTER / LIVE CLIP ========================
    s_ui.poster_layer = lv_obj_create(parent);
    lv_obj_remove_style_all(s_ui.poster_layer);
    lv_obj_set_pos(s_ui.poster_layer, 0, 0);
    lv_obj_set_size(s_ui.poster_layer, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(s_ui.poster_layer, UI_COLOR_BG, 0);
    lv_obj_set_style_bg_opa(s_ui.poster_layer, LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(s_ui.poster_layer, 0, 0);
    lv_obj_set_style_pad_all(s_ui.poster_layer, 0, 0);
    lv_obj_clear_flag(s_ui.poster_layer, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_add_flag(s_ui.poster_layer, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_SCROLL_CHAIN_HOR | LV_OBJ_FLAG_HIDDEN);

    s_ui.poster_img = lv_image_create(s_ui.poster_layer);
    lv_obj_clear_flag(s_ui.poster_img, LV_OBJ_FLAG_CLICKABLE);
    if (s_has_decoded) {
        show_image();
    }

    // A 20 px low-contrast close mark with a 56 px touch target.
    lv_obj_t *exit_btn = lv_button_create(s_ui.poster_layer);
    lv_obj_remove_style_all(exit_btn);
    lv_obj_set_size(exit_btn, 20, 20);
    lv_obj_align(exit_btn, LV_ALIGN_TOP_RIGHT, -18, 18);
    lv_obj_set_ext_click_area(exit_btn, 18);
    lv_obj_set_style_radius(exit_btn, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_bg_color(exit_btn, lv_color_black(), 0);
    lv_obj_set_style_bg_opa(exit_btn, LV_OPA_20, 0);
    lv_obj_set_style_bg_opa(exit_btn, LV_OPA_60, LV_STATE_PRESSED);
    lv_obj_t *mark = ui_create_label(exit_btn, "x", &font_monolith_14, lv_color_white(), 0);
    lv_obj_set_style_text_opa(mark, LV_OPA_50, 0);
    lv_obj_center(mark);
    lv_obj_add_event_cb(exit_btn, on_toggle_view_clicked, LV_EVENT_CLICKED, NULL);

    // 公共右上角极简切视图按钮
    s_ui.toggle_btn = lv_button_create(s_ui.clock_layer);
    lv_obj_set_size(s_ui.toggle_btn, 138, 32);
    lv_obj_align(s_ui.toggle_btn, LV_ALIGN_TOP_RIGHT, -GAL_MX, 20);
    lv_obj_set_style_radius(s_ui.toggle_btn, 4, 0);
    lv_obj_set_style_bg_color(s_ui.toggle_btn, lv_color_hex(0x0A0A0D), 0);
    lv_obj_set_style_bg_opa(s_ui.toggle_btn, LV_OPA_80, 0);
    lv_obj_set_style_border_width(s_ui.toggle_btn, 1, 0);
    lv_obj_set_style_border_color(s_ui.toggle_btn, UI_COLOR_RULE, 0);
    lv_obj_set_style_shadow_width(s_ui.toggle_btn, 0, 0);
    lv_obj_add_event_cb(s_ui.toggle_btn, on_toggle_view_clicked, LV_EVENT_CLICKED, NULL);
    s_ui.toggle_lbl = ui_create_label(s_ui.toggle_btn, "POSTERS (0)", &font_monolith_14, lv_color_hex(0xF5F5F3), 1);
    lv_obj_center(s_ui.toggle_lbl);

    refresh_view_visibility();
}

void mode_gallery_show_slot(uint8_t slot)
{
    if (slot == GALLERY_CLOCK_SLOT) {
        s_poster_mode = s_clip_mode = false;
        refresh_view_visibility();
        return;
    }
    if (slot >= GALLERY_MAX_SLOTS && slot != GALLERY_CLIP_SLOT) return;
    s_clip_mode = (slot == GALLERY_CLIP_SLOT);
    if (!s_clip_mode) s_cur_slot = slot;
    s_poster_mode = true;
    if (s_active || s_asset_requested) {
        if (!load_slot_into_image(slot)) {
            s_poster_mode = s_clip_mode = false;
        }
    }
    refresh_view_visibility();
}

uint8_t mode_gallery_selected_slot(void)
{
    if (!s_poster_mode) return GALLERY_CLOCK_SLOT;
    return s_clip_mode ? GALLERY_CLIP_SLOT : s_cur_slot;
}

static int64_t clip_period_us(void)
{
    return 1000000LL / (s_clip_fps > 0 ? s_clip_fps : 12);
}

uint32_t mode_gallery_next_tick_ms(uint32_t idle_ms, int64_t tick_start_us)
{
    if (s_loading && idle_ms > 16) return 16;
    if (!s_poster_mode || !s_clip_mode || s_clip_frames <= 1) return idle_ms;
    // LVGL 的 period 从回调开始计时，不能再减一次 JPEG 解码时间。
    const int64_t remaining = s_last_clip_frame_us + clip_period_us() - tick_start_us;
    if (remaining <= 0) return 1;
    const uint32_t delay = (uint32_t)((remaining + 999) / 1000);
    return delay < idle_ms ? delay : idle_ms;
}

void mode_gallery_update(const telemetry_snapshot_t *tel, bool visible)
{
    if (tel == NULL || s_ui.clock_layer == NULL) return;

    const lv_color_t accent = ui_accent_color(tel->accent_rgb);
    gallery_info_t info = {0};
    gallery_store_get_info(&info);

    const bool cfg_changed = (tel->config_version != s_ui.last_cfg_ver);
    const bool gal_changed = (info.version != s_ui.last_gal_ver);
    if (cfg_changed || gal_changed) {
        s_ui.last_cfg_ver = tel->config_version;
        s_ui.last_gal_ver = info.version;
        s_ui.dial_st.accent = accent;
        s_ui.vernier_st.accent = accent;
        for (int i = 0; i < 3; i++) ui_set_text_color_if_changed(s_ui.idx_lbls[i], accent);
        ui_set_text_color_if_changed(s_ui.ss_lbl, accent);
        ui_set_text_color_if_changed(s_ui.foot_w_unit, accent);
        lv_obj_invalidate(s_ui.dial_obj);
        lv_obj_invalidate(s_ui.vernier_obj);

        char sc[24];
        if (info.has_clip) snprintf(sc, sizeof(sc), "LIVE • %u/10", (unsigned)info.slot_count);
        else snprintf(sc, sizeof(sc), "%u / 10", (unsigned)info.slot_count);
        ui_label_set_text_if_changed(s_ui.slot_count_lbl, sc);

        for (uint8_t i = 0; i < GALLERY_MAX_SLOTS; i++) {
            const bool occ = ((info.slot_mask & (uint16_t)(1U << i)) != 0);
            ui_set_bg_color_if_changed(s_ui.slot_leds[i], occ ? accent : UI_COLOR_TRACK);
            ui_set_text_color_if_changed(s_ui.slot_lbls[i], occ ? UI_COLOR_WHITE : UI_COLOR_DIM);
            lv_obj_set_style_border_color(s_ui.slot_btns[i], occ ? UI_COLOR_SILVER : UI_COLOR_RULE, 0);
        }
        if (info.slot_count == 0 && !info.has_clip) {
            s_poster_mode = false;
            s_clip_mode = false;
            s_has_decoded = false;
            ui_label_set_text_if_changed(s_ui.hint_lbl, "DRAG JPG / PNG / GIF INTO MONOLITH STUDIO");
        } else if (info.has_clip) {
            char hbuf[96];
            snprintf(hbuf, sizeof(hbuf), "LIVE CLIP READY (%uF @ %uFPS) + %u POSTERS",
                     (unsigned)info.clip_frames, (unsigned)info.clip_fps, (unsigned)info.slot_count);
            ui_label_set_text_if_changed(s_ui.hint_lbl, hbuf);
        } else {
            char hbuf[80];
            snprintf(hbuf, sizeof(hbuf), "%u FILM FRAME(S) STORED • TAP ANY LIT FRAME",
                     (unsigned)info.slot_count);
            ui_label_set_text_if_changed(s_ui.hint_lbl, hbuf);
        }
        refresh_view_visibility();
    }

    if (visible && s_active && s_poster_mode && !s_asset_requested) {
        if (!selected_exists(&info) ||
            !load_slot_into_image(s_clip_mode ? GALLERY_CLIP_SLOT : s_cur_slot)) {
            s_poster_mode = s_clip_mode = false;
            refresh_view_visibility();
        }
    }
    if (s_loading) poll_asset();
    if (!s_loading && visible && s_poster_mode && s_clip_mode && s_clip_frames > 1) {
        const int64_t now = esp_timer_get_time();
        const int64_t frame_us = clip_period_us();
        if ((now - s_last_clip_frame_us) >= frame_us) {
            // 按时间轴推进，解码慢或回到前台时不连续补解过期帧。
            const int64_t steps = (now - s_last_clip_frame_us) / frame_us;
            s_last_clip_frame_us += steps * frame_us;
            s_clip_cur_frame = (uint16_t)((s_clip_cur_frame + steps) % s_clip_frames);
            if (gallery_clip_present(s_clip_cur_frame, &s_img_dsc)) {
                lv_obj_invalidate(s_ui.poster_img);
            }
        }
    }

    if (mode_gallery_fullscreen()) return;

    gallery_time_t tm = {0};
    gallery_store_get_time(&tm);
    if (tm.second != s_ui.last_sec || cfg_changed || gal_changed) {
        s_ui.last_sec = tm.second;
        s_ui.dial_st.hour = tm.hour;
        s_ui.dial_st.min = tm.minute;
        s_ui.dial_st.sec = tm.second;
        s_ui.vernier_st.sec = tm.second;
        lv_obj_invalidate(s_ui.dial_obj);
        lv_obj_invalidate(s_ui.vernier_obj);

        char b[48];
        snprintf(b, sizeof(b), "%02u:%02u", (unsigned)tm.hour, (unsigned)tm.minute);
        ui_label_set_text_if_changed(s_ui.hm_lbl, b);
        snprintf(b, sizeof(b), ":%02u", (unsigned)tm.second);
        ui_label_set_text_if_changed(s_ui.ss_lbl, b);

        static const char *s_wday[7] = { "SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT" };
        static const char *s_mon[12] = { "JAN", "FEB", "MAR", "APR", "MAY", "JUN",
                                         "JUL", "AUG", "SEP", "OCT", "NOV", "DEC" };
        if (tm.synced) {
            snprintf(b, sizeof(b), "%s • %s %02u • %04u",
                     s_wday[tm.wday % 7], s_mon[(tm.month - 1) % 12], (unsigned)tm.day, (unsigned)tm.year);
        } else {
            snprintf(b, sizeof(b), "UPTIME • WAITING PC SYNC");
        }
        ui_label_set_text_if_changed(s_ui.date_lbl, b);
    }

    char cbuf[12], gbuf[12], pbuf[12];
    TEL_FORMAT(cbuf, &tel->smooth, TEL_CPU_TEMP, "%dC", (int)lroundf(tel->smooth.cpu_temp));
    TEL_FORMAT(gbuf, &tel->smooth, TEL_GPU_TEMP, "%dC", (int)lroundf(tel->smooth.gpu_temp));
    TEL_FORMAT(pbuf, &tel->smooth, TEL_POWER, "%d", (int)lroundf(tel->smooth.cpu_power_w + tel->smooth.gpu_power_w));
    ui_label_set_text_if_changed(s_ui.foot_cpu, cbuf);
    ui_label_set_text_if_changed(s_ui.foot_gpu, gbuf);
    ui_label_set_text_if_changed(s_ui.foot_pwr, pbuf);
    ui_set_text_color_if_changed(s_ui.foot_cpu, (tel->smooth.cpu_temp >= (float)tel->cpu_alert_c) ? UI_COLOR_RED : UI_COLOR_WHITE);
    ui_set_text_color_if_changed(s_ui.foot_gpu, (tel->smooth.gpu_temp >= (float)tel->gpu_alert_c) ? UI_COLOR_RED : UI_COLOR_WHITE);
}
