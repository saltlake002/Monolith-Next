// Headless LVGL regression fixture. Same panel geometry, fonts and RGB888 pixels as the UI.
#include <stdio.h>
#ifdef _WIN32
#include <io.h>
#include <fcntl.h>
#endif
#include <string.h>
#include "ui/ui_theme.h"
#include "ui/ai_format.h"
#include "ui/scenes.h"
int test_runtime(void);
#include "ui/widgets/ui_dock.h"
#include "ui/face_swiss.h"
#include "ui/face_braun.h"
#include "ui/face_matrix.h"
#include "ui/face_avionics.h"

static uint8_t pixels[UI_SCREEN_W * UI_SCREEN_H * 3];
static unsigned flushes, area_px;
int test_swipe(lv_display_t *disp, uint8_t *pixels, unsigned *area_px);

static void flush(lv_display_t *disp, const lv_area_t *a, uint8_t *buf)
{
    (void)buf;
    ++flushes;
    area_px += lv_area_get_size(a);
    lv_display_flush_ready(disp);
}

static void ignore_click(lv_event_t *e) { (void)e; }

static void sample(telemetry_snapshot_t *s, unsigned step)
{
    if (step == 0) {
        *s = (telemetry_snapshot_t){
            .cpu_short = "9850X3D", .gpu_short = "RX 7800 XT",
            .cpu_full = "RYZEN 7 9850X3D", .gpu_full = "RADEON RX 7800 XT",
            .accent_rgb = 0xe52521, .cpu_alert_c = 82, .gpu_alert_c = 82,
            .config_version = 1, .hist_version = 1, .mode = TELEMETRY_MODE_LIVE,
            .smooth = {.valid = TEL_ALL, .cpu_usage = 44, .cpu_temp = 58, .cpu_clock_mhz = 5180,
                       .cpu_power_w = 64, .gpu_usage = 80, .gpu_temp = 66, .gpu_clock_mhz = 2610,
                       .gpu_power_w = 215, .vram_used_gb = 10.6f, .vram_total_gb = 16,
                       .ram_used_gb = 16.4f, .ram_total_gb = 32, .fps = 148, .fps_1p_low = 118}
        };
        for (int i = 0; i < TELEMETRY_HISTORY_LEN; ++i) {
            s->hist_cpu_usage[i] = (i * 7) % 101;
            s->hist_gpu_usage[i] = (i * 13) % 101;
        }
    }
    switch (step) {
        case 1: break; // repeat, without invalidations
        case 2: s->smooth.fps = 149; s->smooth.cpu_temp = 59; break;
        case 3: s->smooth.ram_used_gb = 18; s->smooth.cpu_power_w = 85;
                s->hist_cpu_usage[59] = 42; ++s->hist_version; break;
        case 4: s->smooth.fps = 0; s->smooth.gpu_temp = 91; break;
        case 5: s->accent_rgb = 0x008acc; ++s->config_version; break;
        case 6: s->smooth = (telemetry_metrics_t){0}; break;
        case 7: s->smooth.valid = TEL_ALL; s->smooth.fps = 99; s->smooth.cpu_temp = 100; break;
        case 8: s->smooth.fps = 100; s->smooth.cpu_temp = 81; break;
    }
    s->raw = s->smooth;
}

// Emit raw frames on stdout so comparisons don't depend on a PNG encoder.
int main(void)
{
    void (*create[])(lv_obj_t *) = {face_swiss_create, face_braun_create, face_matrix_create, face_avionics_create};
    void (*update[])(const telemetry_snapshot_t *) = {face_swiss_update, face_braun_update, face_matrix_update, face_avionics_update};
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    lv_init();
    int test = test_runtime();
    if (test) { fprintf(stderr, "runtime failure %d#", test); return 1; }
    lv_display_t *disp = lv_display_create(UI_SCREEN_W, UI_SCREEN_H);
    lv_display_set_color_format(disp, LV_COLOR_FORMAT_RGB888);
    lv_display_set_buffers(disp, pixels, NULL, sizeof(pixels), LV_DISPLAY_RENDER_MODE_DIRECT);
    lv_display_set_flush_cb(disp, flush);
    lv_obj_t *screen = lv_screen_active();
    lv_obj_clear_flag(screen, LV_OBJ_FLAG_SCROLLABLE);
    for (int light = 0; light < 2; ++light) {
        ui_theme_set_light(light);
        for (unsigned face = 0; face < 4; ++face) {
            lv_obj_clean(screen);
            lv_obj_set_style_bg_color(screen, UI_COLOR_BG, 0);
            lv_obj_t *page = lv_obj_create(screen);
            lv_obj_set_size(page, UI_SCREEN_W, UI_CONTENT_H);
            lv_obj_set_style_border_width(page, 0, 0);
            lv_obj_set_style_radius(page, 0, 0);
            lv_obj_set_style_pad_all(page, 0, 0);
            lv_obj_clear_flag(page, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
            create[face](page);
            static const char *tabs[] = UI_DOCK_LABELS;
            ui_dock_t dock;
            ui_dock_create(&dock, screen, tabs, ignore_click);
            telemetry_snapshot_t s = {0};
            for (unsigned step = 0; step < 9; ++step) {
                sample(&s, step);
                flushes = area_px = 0;
                update[face](&s);
                // Keep the same page while exercising selection of all five tabs.
                if (step == 0 || step >= 5) {
                    ui_dock_select(&dock, step < 5 ? 0 : step - 4, ui_accent_color(s.accent_rgb));
                }
                lv_refr_now(disp);
                fprintf(stderr, "%d %u %u %u %u\n", light, face, step, flushes, area_px);
                if (fwrite(pixels, sizeof(pixels), 1, stdout) != 1) return 1;
            }
        }
    }
    for (int light = 0; light < 2; ++light) {
        ui_theme_set_light(light);
        int rc = test_swipe(disp, pixels, &area_px);
        if (rc != 0) {
            fprintf(stderr, "swipe failure at line %d px=%u light=%d#", rc, area_px, light);
            return 1;
        }
    }
    for (int light = 0; light < 2; ++light) {
        ui_theme_set_light(light);
        lv_obj_clean(screen);
        lv_obj_t *pages[UI_DOCK_COUNT];
        for (int i = 0; i < UI_DOCK_COUNT; ++i) {
            pages[i] = lv_obj_create(screen);
            lv_obj_remove_style_all(pages[i]);
            lv_obj_set_size(pages[i], UI_SCREEN_W, UI_CONTENT_H);
            lv_obj_set_style_bg_color(pages[i], UI_COLOR_BG, 0);
            lv_obj_set_style_bg_opa(pages[i], LV_OPA_COVER, 0);
            lv_obj_clear_flag(pages[i], LV_OBJ_FLAG_SCROLLABLE);
        }
        scenes_create(pages, 0, NULL);
        static const char *tabs[] = UI_DOCK_LABELS;
        ui_dock_t dock;
        ui_dock_create(&dock, screen, tabs, ignore_click);
        telemetry_snapshot_t tel;
        sample(&tel, 0);
        ai_snapshot_t ai = {.has_live=true, .version=1, .active_cnt=1,
            .beacon_state=AI_STATE_WORKING, .codex_state=AI_STATE_WORKING, .usage_mask=7};
        // Synthetic users exercise real zeroes, expired quotas and long sessions.
        ai.run_sec = light ? 6000 : 85;
        ai.beacon_state = ai.codex_state = light ? AI_STATE_ATTN : AI_STATE_WORKING;
        strcpy(ai.headline, light ? "NEEDS ATTENTION" : "CODEX + T3");
        strcpy(ai.codex_model, "CODEX");
        ai.today_tok_k = ai.periods[2].codex_k = 860;
        ai.periods[0] = (ai_usage_period_t){.total_k=14200, .agy_k=3100, .codex_k=11100,
            .input_k=5200, .cache_k=7000, .output_k=2000, .sessions=128, .saved_cents=6195};
        ai.quotas[0] = (ai_quota_slot_t){AI_PROV_CODEX, 73, 65, "2H 18M", "SESSION 5H"};
        ai.quotas[1] = (ai_quota_slot_t){AI_PROV_CODEX, 46, 30, "3D", "WEEKLY 7D"};
        ai.quotas[2] = (ai_quota_slot_t){AI_PROV_ANTIGRAVITY, 0, 2, "6M", "GEMINI 5H"};
        ai.quotas[3] = (ai_quota_slot_t){AI_PROV_ANTIGRAVITY, 29, 31, "4D", "GEMINI 7D"};
        ai.quotas[4] = (ai_quota_slot_t){AI_PROV_ANTIGRAVITY, -1, -1, "--", "CLAUDE/GPT 5H"};
        ai.quotas[5] = (ai_quota_slot_t){AI_PROV_ANTIGRAVITY, -1, -1, "--", "CLAUDE/GPT 7D"};
        ai.models[0] = (ai_model_entry_t){AI_PROV_CODEX, 11100, 8500, 78, "CODEX"};
        ai.models[1] = (ai_model_entry_t){AI_PROV_ANTIGRAVITY, 3100, 1000, 22, "GEMINI"};
        for (unsigned j=0; j<AI_CURVE_DAYS; ++j) {
            ai.curve_agy[j] = (j * 7 + j / 3) % 15;
            ai.curve_codex[j] = 8 + (j * 3 + j / 5) % 28;
        }
        for (unsigned j=0; j<AI_HEAT_DAYS; ++j) ai.heat[j] = (j * 13 + j / 4 + j / 7) % 5;
        for (int i = 0; i < UI_DOCK_COUNT; ++i) {
            for (int j = 0; j < UI_DOCK_COUNT; ++j) {
                if (i == j) lv_obj_clear_flag(pages[j], LV_OBJ_FLAG_HIDDEN);
                else lv_obj_add_flag(pages[j], LV_OBJ_FLAG_HIDDEN);
            }
            scenes_tick(i, 0.016f, &ai);
            scenes_refresh(&tel, &ai, i, false, NULL);
            ui_dock_select(&dock, i, ui_accent_color(tel.accent_rgb));
            lv_refr_now(disp);
            for (int j = 0; j < UI_DOCK_COUNT; ++j) {
                lv_obj_t *hit = lv_obj_get_parent(dock.tiles[j]);
                if (lv_obj_get_width(hit) != 88 || lv_obj_get_height(hit) != 76 ||
                    !lv_obj_has_flag(hit, LV_OBJ_FLAG_CLICKABLE) ||
                    lv_obj_has_flag(dock.tiles[j], LV_OBJ_FLAG_CLICKABLE) ||
                    (lv_obj_get_style_bg_opa(dock.tiles[j], 0) == LV_OPA_COVER) != (j == i)) return 1;
            }
            if (fwrite(pixels, sizeof(pixels), 1, stdout) != 1) return 1;
        }
        lv_color_t white = ui_accent_color(0xf5f5f3);
        ui_dock_select(&dock, 4, white);
        lv_refr_now(disp);
        if (lv_color_eq(white, UI_COLOR_SURFACE_HI) ||
            !lv_color_eq(lv_obj_get_style_bg_color(dock.bars[4], 0), white)) return 1;
    }
    char text[16];
    const uint64_t counts[] = {0, 999, 1000, 999499, 999500, UINT64_MAX};
    const char *expected[] = {"0", "999K", "1.0M", "999M", "1.0B", "18.4Z"};
    for (unsigned i = 0; i < sizeof(counts) / sizeof(counts[0]); ++i) {
        ui_format_tokens(counts[i], text, sizeof(text));
        if (strcmp(text, expected[i])) return 1;
    }
    if (strcmp(ui_format_elapsed(3599, text, sizeof(text)), "MM:SS") || strcmp(text, "59:59")) return 1;
    if (strcmp(ui_format_elapsed(6000, text, sizeof(text)), "HH:MM") || strcmp(text, "01:40")) return 1;
    if (strcmp(ui_format_elapsed(360000, text, sizeof(text)), "HOURS") || strcmp(text, "100H")) return 1;
    return fflush(stdout) == 0 ? 0 : 1;
}
