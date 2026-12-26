// -*- coding: utf-8 -*-
// Monolith v5.1 纯二进制协议解析器（零堆分配）：$PING 握手发现 + B5/X5 结构化 CRC32 二进制帧

#include "protocol.h"
#include "bsp_display.h"
#include "bsp_touch.h"
#include "usb_ota.h"
#include "wire.h"
#include "usb_link.h"
#include "esp_timer.h"
#include "core/ai_store.h"
#include "core/audio_store.h"
#include "core/gallery_store.h"
#include "core/telemetry_store.h"
#include "ui/ui_manager.h"

#include <limits.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_app_desc.h"
#include "esp_heap_caps.h"

#define LINE_BUF_MAX 64

static protocol_callbacks_t s_cbs = {0};
static char s_line[LINE_BUF_MAX];
static size_t s_pos = 0;

static int hex_nibble(char c)
{
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    return -1;
}

static int b36_digit(char c)
{
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'A' && c <= 'Z') return c - 'A' + 10;
    if (c >= 'a' && c <= 'z') return c - 'a' + 10;
    return -1;
}

static bool parse_hex_rgb6(const char *s, size_t len, uint32_t *out_rgb)
{
    if (len != 6) return false;
    uint32_t rgb = 0;
    for (int i = 0; i < 6; i++) {
        const int nib = hex_nibble(s[i]);
        if (nib < 0) return false;
        rgb = (rgb << 4) | (uint32_t)nib;
    }
    *out_rgb = rgb;
    return true;
}

static bool parse_b36_array(const char *s, size_t len, uint8_t *out, size_t count)
{
    if (len != count) return false;
    for (size_t i = 0; i < count; i++) {
        const int d = b36_digit(s[i]);
        if (d < 0) return false;
        out[i] = (uint8_t)d;
    }
    return true;
}

static bool parse_heat_array(const char *s, size_t len, uint8_t *out, size_t count)
{
    if (len != count) return false;
    for (size_t i = 0; i < count; i++) {
        if (s[i] < '0' || s[i] > '4') return false;
        out[i] = (uint8_t)(s[i] - '0');
    }
    return true;
}

static bool split_media_compound(char *compound, const char **out_title,
                                 const char **out_artist, const char **out_source)
{
    char *bar1 = strchr(compound, '|');
    if (bar1 == NULL) return false;
    *bar1 = '\0';
    char *artist = bar1 + 1;
    char *bar2 = strchr(artist, '|');
    const char *source = "WASAPI";
    if (bar2 != NULL) {
        *bar2 = '\0';
        source = bar2 + 1;
    }
    *out_title = compound;
    *out_artist = artist;
    *out_source = source;
    return true;
}

static bool split_beacon_compound(char *compound, const char **out_agy_m,
                                  const char **out_cdx_m, const char **out_head)
{
    char *sep1 = strchr(compound, '|');
    char *sep2 = sep1 ? strchr(sep1 + 1, '|') : NULL;
    if (sep1 == NULL || sep2 == NULL) return false;
    *sep1 = '\0';
    *sep2 = '\0';
    *out_agy_m = compound;
    *out_cdx_m = sep1 + 1;
    *out_head = sep2 + 1;
    return true;
}

// ============================================================================
// 共享业务处理入口（旧文本协议与 X5 二进制协议均在校验字段后调用）
// ============================================================================

static void exec_perf(void)
{
    bsp_touch_perf_t tp = {0};
    bsp_display_perf_t dp = {0};
    ui_manager_perf_t up = {0};
    bsp_touch_get_perf(&tp);
    bsp_display_get_perf(&dp);
    ui_manager_get_perf(&up);

    // Heap walking and formatting stay off the rendering task.
    multi_heap_info_t ram;
    heap_caps_get_info(&ram, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    uint32_t failures, dropped;
    usb_link_get_tx_stats(&failures, &dropped);
    enum { FIELD_COUNT = 37 };
    // Only the USB reader formats PERF. The writer completes before this buffer is reused.
    static char f[FIELD_COUNT][32];
    const char *ptrs[FIELD_COUNT];
    snprintf(f[0],  sizeof(f[0]),  "i2c=%lu",       (unsigned long)tp.i2c_khz);
    snprintf(f[1],  sizeof(f[1]),  "int=%lu",       (unsigned long)tp.int_reads);
    snprintf(f[2],  sizeof(f[2]),  "poll=%lu",      (unsigned long)tp.poll_reads);
    snprintf(f[3],  sizeof(f[3]),  "tpus=%lu/%lu",  (unsigned long)tp.avg_read_us, (unsigned long)tp.max_read_us);
    snprintf(f[4],  sizeof(f[4]),  "tperr=%lu",     (unsigned long)tp.err_reads);
    snprintf(f[5],  sizeof(f[5]),  "chk=%u",        tp.has_chksum ? 1U : 0U);
    snprintf(f[6],  sizeof(f[6]),  "frames=%lu",    (unsigned long)dp.swipe_frames);
    snprintf(f[7],  sizeof(f[7]),  "dur=%lu",       (unsigned long)dp.swipe_dur_ms);
    snprintf(f[8],  sizeof(f[8]),  "wait=%lu",      (unsigned long)dp.swipe_avg_wait_us);
    snprintf(f[9],  sizeof(f[9]),  "ppa=%lu",       (unsigned long)dp.swipe_avg_ppa_us);
    snprintf(f[10], sizeof(f[10]), "fmax=%lu",      (unsigned long)dp.swipe_max_frame_us);
    snprintf(f[11], sizeof(f[11]), "fail=%lu",      (unsigned long)dp.swipe_fail_cnt);
    snprintf(f[12], sizeof(f[12]), "cap=%lu",       (unsigned long)dp.capture_last_us);
    snprintf(f[13], sizeof(f[13]), "rst=%lu",       (unsigned long)dp.restore_last_us);
    snprintf(f[14], sizeof(f[14]), "invpx=%lu",     (unsigned long)dp.swipe_max_inv_px);
    snprintf(f[15], sizeof(f[15]), "enter=%lu",     (unsigned long)up.last_enter_us);
    snprintf(f[16], sizeof(f[16]), "snap=%lu",      (unsigned long)up.last_snap_us);
    snprintf(f[17], sizeof(f[17]), "land=%lu",      (unsigned long)up.last_land_us);
    snprintf(f[18], sizeof(f[18]), "hit=%lu",       (unsigned long)up.prewarm_hits);
    snprintf(f[19], sizeof(f[19]), "miss=%lu",      (unsigned long)up.sync_misses);
    snprintf(f[20], sizeof(f[20]), "shift=%u",      (unsigned)up.shift_step);
    snprintf(f[21], sizeof(f[21]), "slots=%u",      (unsigned)up.slots_ready);
    snprintf(f[22], sizeof(f[22]), "first=%lu",     (unsigned long)dp.swipe_first_us);
    snprintf(f[23], sizeof(f[23]), "landframe=%lu", (unsigned long)dp.landing_frame_us);
    snprintf(f[24], sizeof(f[24]), "landpx=%lu",    (unsigned long)dp.landing_pixels);
    snprintf(f[25], sizeof(f[25]), "fn=%lu",       (unsigned long)dp.frame_count);
    snprintf(f[26], sizeof(f[26]), "f50=%lu",      (unsigned long)dp.frame_p50_us);
    snprintf(f[27], sizeof(f[27]), "f95=%lu",      (unsigned long)dp.frame_p95_us);
    snprintf(f[28], sizeof(f[28]), "fpeak=%lu",    (unsigned long)dp.frame_max_us);
    snprintf(f[29], sizeof(f[29]), "tn=%lu",       (unsigned long)dp.touch_count);
    snprintf(f[30], sizeof(f[30]), "input95=%lu",  (unsigned long)dp.input_p95_us);
    snprintf(f[31], sizeof(f[31]), "touch95=%lu",  (unsigned long)dp.touch_p95_us);
    snprintf(f[32], sizeof(f[32]), "psused=%lu",   (unsigned long)ram.total_allocated_bytes);
    snprintf(f[33], sizeof(f[33]), "psfree=%lu",   (unsigned long)ram.total_free_bytes);
    snprintf(f[34], sizeof(f[34]), "psblock=%lu",  (unsigned long)ram.largest_free_block);
    snprintf(f[35], sizeof(f[35]), "txfail=%lu",   (unsigned long)failures);
    snprintf(f[36], sizeof(f[36]), "txdrop=%lu",   (unsigned long)dropped);
    for (size_t i = 0; i < FIELD_COUNT; i++) ptrs[i] = f[i];
    usb_link_emit_perf(ptrs, FIELD_COUNT);
}

static void exec_time(uint16_t y, uint8_t mon, uint8_t d, uint8_t h, uint8_t min, uint8_t s, uint8_t wday)
{
    gallery_store_set_time(y, mon, d, h, min, s, wday);
}

static void exec_brightness(uint8_t pct)
{
    if (s_cbs.on_brightness_req != NULL) s_cbs.on_brightness_req(pct);
}

static void exec_face(uint8_t face)
{
    if (s_cbs.on_page_req != NULL) s_cbs.on_page_req(face);
}

static void exec_mode(uint8_t mode)
{
    if (s_cbs.on_mode_req != NULL) s_cbs.on_mode_req(mode);
}

static void exec_dim(bool dim)
{
    if (s_cbs.on_dim_req != NULL) s_cbs.on_dim_req(dim);
}

static void exec_theme(uint32_t rgb, uint8_t cpu_alert, uint8_t gpu_alert)
{
    telemetry_store_set_theme(rgb, cpu_alert, gpu_alert);
    if (s_cbs.on_theme_req != NULL) s_cbs.on_theme_req();
}

static void exec_nameplates(const char *cs, const char *cf, const char *gs, const char *gf)
{
    telemetry_store_set_nameplates(cs, cf, gs, gf);
}

static void exec_sleep(bool sleep)
{
    if (s_cbs.on_sleep_req != NULL) s_cbs.on_sleep_req(sleep);
}

static void exec_rot180(bool rot)
{
    if (s_cbs.on_rot180_req != NULL) s_cbs.on_rot180_req(rot);
}

static void exec_light(bool light)
{
    if (s_cbs.on_light_req != NULL) s_cbs.on_light_req(light);
}

static void exec_lock(bool locked)
{
    if (s_cbs.on_lock_req != NULL) s_cbs.on_lock_req(locked);
}

static void exec_audio(const uint8_t bins[AUDIO_BAND_COUNT], uint8_t pl, uint8_t pr, uint8_t vol, bool muted)
{
    audio_store_push_spectrum(bins, pl, pr, vol, muted);
}

static void exec_media(bool playing, uint32_t pos, uint32_t dur,
                       const char *title, const char *artist, const char *source)
{
    audio_store_push_media(playing, pos, dur, title, artist, source);
}

static void exec_ai_beacon(uint8_t st, uint8_t act, uint32_t run_s,
                           uint8_t agy_st, uint32_t agy_age,
                           uint8_t cdx_st, uint32_t cdx_age,
                           uint64_t tok_k, uint32_t cost_c,
                           const char *agy_m, const char *cdx_m, const char *head)
{
    ai_store_push_beacon(st, act, run_s, agy_st, agy_age, cdx_st, cdx_age,
                         tok_k, cost_c, agy_m, cdx_m, head);
}

static void exec_ai_quota(uint8_t slot, uint8_t prov, int8_t rem, int8_t pace,
                          const char *rst, const char *label)
{
    ai_store_push_quota(slot, prov, rem, pace, rst, label);
}

static void exec_ai_usage_na(uint8_t per)
{
    ai_store_clear_usage(per);
}

static void exec_ai_usage(uint8_t per, uint64_t tot, uint64_t agy, uint64_t cdx,
                          uint64_t inp, uint64_t cac, uint64_t outp,
                          uint32_t sess, uint32_t cost, uint32_t saved)
{
    ai_store_push_usage(per, tot, agy, cdx, inp, cac, outp, sess, cost, saved);
}

static void exec_ai_model(uint8_t idx, uint8_t prov, uint64_t tok, uint32_t cost, uint8_t pct, const char *name)
{
    ai_store_push_model(idx, prov, tok, cost, pct, name);
}

static void exec_ai_hist_na(void)
{
    static const uint8_t empty[AI_HEAT_DAYS] = {0};
    ai_store_push_hist(empty, empty, empty, NULL, NULL, NULL, NULL);
}

static void exec_ai_hist(const uint8_t agy[AI_CURVE_DAYS], const uint8_t cdx[AI_CURVE_DAYS],
                         const uint8_t heat[AI_HEAT_DAYS],
                         const char *m0, const char *m1, const char *m2, const char *m3)
{
    ai_store_push_hist(agy, cdx, heat, m0, m1, m2, m3);
}

static void exec_gal_put(uint8_t slot, uint32_t sz, const char *sha)
{
    if (s_cbs.on_gal_put != NULL) s_cbs.on_gal_put(slot, sz, sha);
}

static void exec_ota_begin(uint32_t sz, const char *sha)
{
    if (s_cbs.on_ota_begin != NULL) s_cbs.on_ota_begin(sz, sha);
}

// ============================================================================
// $PING 端口发现握手（唯一保留的 ASCII 行指令，其余全部走 B5/X5 二进制帧）
// ============================================================================

static void handle_line(const char *line)
{
    if (strcmp(line, "$PING") != 0 && strcmp(line, "$PING*10") != 0) {
        return;
    }
    usb_link_reset_session();
    if (!usb_ota_boot_ready()) return;
    if (s_cbs.on_reply != NULL) {
        char pong[72];
        const esp_app_desc_t *desc = esp_app_get_description();
        const int n = snprintf(pong, sizeof(pong),
                               "$PONG,case-subscreen,440x1920,v5.1-%02X%02X%02X,%s,B5,X5\n",
                               desc ? desc->app_elf_sha256[0] : 0,
                               desc ? desc->app_elf_sha256[1] : 0,
                               desc ? desc->app_elf_sha256[2] : 0,
                               usb_ota_running_partition_label());
        if (n > 0) s_cbs.on_reply(pong, (size_t)n);
    }
}

// ============================================================================
// X5 直接字段解码（零文本重组、零 XOR、复用共享业务处理函数）
// ============================================================================

typedef struct {
    const uint8_t *p;
    size_t rem;
} wire_fields_t;

static bool x5_done(const wire_fields_t *f)
{
    return f->rem == 0;
}

static bool x5_next_str(wire_fields_t *f, char *buf, size_t cap, size_t *out_len)
{
    if (f->rem < 1 || cap == 0) return false;
    const uint8_t tag = f->p[0];
    f->p++;
    f->rem--;
    if (tag == 255) {
        if (f->rem < 4) return false;
        const uint32_t v = wire_u32(f->p);
        f->p += 4;
        f->rem -= 4;
        const int n = snprintf(buf, cap, "%lu", (unsigned long)v);
        if (n < 0 || (size_t)n >= cap) return false;
        if (out_len) *out_len = (size_t)n;
        return true;
    }
    if (f->rem < tag || (size_t)tag >= cap) return false;
    for (size_t i = 0; i < tag; i++) {
        if (f->p[i] < 32) return false;
    }
    if (tag > 0) memcpy(buf, f->p, tag);
    buf[tag] = '\0';
    f->p += tag;
    f->rem -= tag;
    if (out_len) *out_len = tag;
    return true;
}

static bool x5_next_u32(wire_fields_t *f, uint32_t *out)
{
    if (f->rem < 1) return false;
    const uint8_t tag = f->p[0];
    f->p++;
    f->rem--;
    if (tag == 255) {
        if (f->rem < 4) return false;
        *out = wire_u32(f->p);
        f->p += 4;
        f->rem -= 4;
        return true;
    }
    if (tag == 0 || tag > 10 || f->rem < tag) return false;
    char tmp[16];
    memcpy(tmp, f->p, tag);
    tmp[tag] = '\0';
    f->p += tag;
    f->rem -= tag;
    for (size_t i = 0; i < tag; i++) {
        if (tmp[i] < '0' || tmp[i] > '9') return false;
    }
    char *end = NULL;
    const unsigned long long v = strtoull(tmp, &end, 10);
    if (end != tmp + tag || v > UINT32_MAX) return false;
    *out = (uint32_t)v;
    return true;
}

static bool x5_next_u64(wire_fields_t *f, uint64_t *out)
{
    if (f->rem < 1) return false;
    const uint8_t tag = f->p[0];
    f->p++;
    f->rem--;
    if (tag == 255) {
        if (f->rem < 4) return false;
        *out = (uint64_t)wire_u32(f->p);
        f->p += 4;
        f->rem -= 4;
        return true;
    }
    if (tag == 0 || tag > 20 || f->rem < tag) return false;
    char tmp[24];
    memcpy(tmp, f->p, tag);
    tmp[tag] = '\0';
    f->p += tag;
    f->rem -= tag;
    for (size_t i = 0; i < tag; i++) {
        if (tmp[i] < '0' || tmp[i] > '9') return false;
    }
    char *end = NULL;
    const unsigned long long v = strtoull(tmp, &end, 10);
    if (end != tmp + tag) return false;
    *out = (uint64_t)v;
    return true;
}

static bool x5_next_i64(wire_fields_t *f, int64_t *out)
{
    if (f->rem < 1) return false;
    const uint8_t tag = f->p[0];
    f->p++;
    f->rem--;
    if (tag == 255) {
        if (f->rem < 4) return false;
        *out = (int64_t)wire_u32(f->p);
        f->p += 4;
        f->rem -= 4;
        return true;
    }
    if (tag == 0 || tag > 20 || f->rem < tag) return false;
    char tmp[24];
    memcpy(tmp, f->p, tag);
    tmp[tag] = '\0';
    f->p += tag;
    f->rem -= tag;
    char *end = NULL;
    const long long v = strtoll(tmp, &end, 10);
    if (end != tmp + tag) return false;
    *out = (int64_t)v;
    return true;
}

static bool x5_next_raw_slice(wire_fields_t *f, const char **out_ptr, size_t *out_len)
{
    if (f->rem < 1) return false;
    const uint8_t tag = f->p[0];
    if (tag == 255 || f->rem - 1 < tag) return false;
    const uint8_t *s = f->p + 1;
    for (size_t i = 0; i < tag; i++) {
        if (s[i] < 32) return false;
    }
    *out_ptr = (const char *)s;
    *out_len = tag;
    f->p += 1 + tag;
    f->rem -= 1 + tag;
    return true;
}

static wire_rx_t s_binary;
static int64_t s_binary_start;

static bool route_extended(uint8_t ch, uint16_t kind, uint32_t seq, const uint8_t *p, size_t n)
{
    if (ch == WIRE_OTA_DATA_CHANNEL && kind == WIRE_OTA_DATA) {
        return usb_ota_feed_chunk(seq, p, n);
    }
    if (ch == WIRE_GALLERY_DATA_CHANNEL && kind == WIRE_GALLERY_DATA) {
        return gallery_upload_feed_chunk(seq, p, n);
    }
    if (ch == WIRE_PREVIEW_REQUEST_CHANNEL && kind == WIRE_PREVIEW_REQUEST && !n) {
        usb_link_preview(seq);
        return true;
    }

    wire_fields_t f = { .p = p, .rem = n };

    switch (kind) {
    case WIRE_CMD_TIME: {
        uint32_t v[7];
        if (ch != WIRE_CMD_TIME_CHANNEL) return false;
        for (int i = 0; i < 7; i++) if (!x5_next_u32(&f, &v[i])) return false;
        if (!x5_done(&f)) return false;
        exec_time((uint16_t)v[0], (uint8_t)v[1], (uint8_t)v[2],
                  (uint8_t)v[3], (uint8_t)v[4], (uint8_t)v[5], (uint8_t)v[6]);
        return true;
    }
    case WIRE_CMD_B: {
        uint32_t pct = 0;
        if (ch != WIRE_CMD_B_CHANNEL || !x5_next_u32(&f, &pct) || !x5_done(&f) || pct > WIRE_BRIGHTNESS_MAX)
            return false;
        exec_brightness((uint8_t)pct);
        return true;
    }
    case WIRE_CMD_C: {
        const char *hex = NULL;
        size_t hex_len = 0;
        uint32_t rgb = 0, ca = 0, ga = 0;
        if (ch != WIRE_CMD_C_CHANNEL || !x5_next_raw_slice(&f, &hex, &hex_len) ||
            !parse_hex_rgb6(hex, hex_len, &rgb) || !x5_next_u32(&f, &ca) || !x5_next_u32(&f, &ga) ||
            !x5_done(&f) || ca < WIRE_ALERT_MIN || ca > WIRE_ALERT_MAX ||
            ga < WIRE_ALERT_MIN || ga > WIRE_ALERT_MAX) return false;
        exec_theme(rgb, (uint8_t)ca, (uint8_t)ga);
        return true;
    }
    case WIRE_CMD_N: {
        char cs[32], cf[48], gs[32], gf[48];
        if (ch != WIRE_CMD_N_CHANNEL ||
            !x5_next_str(&f, cs, sizeof(cs), NULL) ||
            !x5_next_str(&f, cf, sizeof(cf), NULL) ||
            !x5_next_str(&f, gs, sizeof(gs), NULL) ||
            !x5_next_str(&f, gf, sizeof(gf), NULL) || !x5_done(&f)) return false;
        exec_nameplates(cs, cf, gs, gf);
        return true;
    }
    case WIRE_CMD_S: {
        char sub[12];
        if (ch != WIRE_CMD_S_CHANNEL || !x5_next_str(&f, sub, sizeof(sub), NULL)) return false;
        if (strcmp(sub, "SLEEP") == 0) {
            if (!x5_done(&f)) return false;
            exec_sleep(true);
            return true;
        }
        if (strcmp(sub, "WAKE") == 0) {
            if (!x5_done(&f)) return false;
            exec_sleep(false);
            return true;
        }
        uint32_t flag = 0;
        if (!x5_next_u32(&f, &flag) || !x5_done(&f) || flag > 1) return false;
        if (strcmp(sub, "ROT") == 0) {
            exec_rot180(flag == 1);
            return true;
        }
        if (strcmp(sub, "LIGHT") == 0) {
            exec_light(flag == 1);
            return true;
        }
        if (strcmp(sub, "LOCK") == 0) {
            exec_lock(flag == 1);
            return true;
        }
        return false;
    }
    case WIRE_CMD_DIM: {
        uint32_t dim = 0;
        if (ch != WIRE_CMD_DIM_CHANNEL || !x5_next_u32(&f, &dim) || !x5_done(&f) || dim > 1) return false;
        exec_dim(dim == 1);
        return true;
    }
    case WIRE_CMD_P: {
        uint32_t face = 0;
        if (ch != WIRE_CMD_P_CHANNEL || !x5_next_u32(&f, &face) || !x5_done(&f) || face > WIRE_FACE_MAX)
            return false;
        exec_face((uint8_t)face);
        return true;
    }
    case WIRE_CMD_MODE: {
        uint32_t mode = 0;
        if (ch != WIRE_CMD_MODE_CHANNEL || !x5_next_u32(&f, &mode) || !x5_done(&f) || mode > WIRE_MODE_MAX)
            return false;
        exec_mode((uint8_t)mode);
        return true;
    }
    case WIRE_CMD_A: {
        const char *bstr = NULL;
        size_t blen = 0;
        uint8_t bins[AUDIO_BAND_COUNT];
        uint32_t pl = 0, pr = 0, vol = 0, muted = 0;
        if (ch != WIRE_CMD_A_CHANNEL || !x5_next_raw_slice(&f, &bstr, &blen) ||
            !parse_b36_array(bstr, blen, bins, AUDIO_BAND_COUNT) ||
            !x5_next_u32(&f, &pl) || !x5_next_u32(&f, &pr) ||
            !x5_next_u32(&f, &vol) || !x5_next_u32(&f, &muted) || !x5_done(&f) ||
            pl > WIRE_AUDIO_LEVEL_MAX || pr > WIRE_AUDIO_LEVEL_MAX ||
            vol > WIRE_AUDIO_LEVEL_MAX || muted > 1) return false;
        exec_audio(bins, (uint8_t)pl, (uint8_t)pr, (uint8_t)vol, muted == 1);
        return true;
    }
    case WIRE_CMD_MEDIA: {
        uint32_t playing = 0, pos = 0, dur = 0;
        char compound[160];
        if (ch != WIRE_CMD_MEDIA_CHANNEL || !x5_next_u32(&f, &playing) || playing > 1 ||
            !x5_next_u32(&f, &pos) || !x5_next_u32(&f, &dur) ||
            !x5_next_str(&f, compound, sizeof(compound), NULL) || !x5_done(&f)) return false;
        const char *title = NULL, *artist = NULL, *source = NULL;
        if (!split_media_compound(compound, &title, &artist, &source)) return false;
        exec_media(playing == 1, pos, dur, title, artist, source);
        return true;
    }
    case WIRE_CMD_ART_CLR:
        if (ch != WIRE_CMD_ART_CLR_CHANNEL || !x5_done(&f)) return false;
        audio_store_clear_art();
        return true;
    case WIRE_CMD_NP_CLR:
        if (ch != WIRE_CMD_NP_CLR_CHANNEL || !x5_done(&f)) return false;
        audio_store_clear_np_bmp();
        return true;
    case WIRE_CMD_AI_BEACON: {
        uint32_t st = 0, act = 0, run_s = 0, agy_st = 0, agy_age = 0, cdx_st = 0, cdx_age = 0, cost_c = 0;
        uint64_t tok_k = 0;
        char compound[160];
        if (ch != WIRE_CMD_AI_BEACON_CHANNEL ||
            !x5_next_u32(&f, &st) || !x5_next_u32(&f, &act) || !x5_next_u32(&f, &run_s) ||
            !x5_next_u32(&f, &agy_st) || !x5_next_u32(&f, &agy_age) ||
            !x5_next_u32(&f, &cdx_st) || !x5_next_u32(&f, &cdx_age) ||
            !x5_next_u64(&f, &tok_k) || !x5_next_u32(&f, &cost_c) ||
            !x5_next_str(&f, compound, sizeof(compound), NULL) || !x5_done(&f)) return false;
        const char *am = NULL, *cm = NULL, *hd = NULL;
        if (!split_beacon_compound(compound, &am, &cm, &hd)) return false;
        exec_ai_beacon((uint8_t)st, (uint8_t)act, run_s,
                       (uint8_t)agy_st, agy_age, (uint8_t)cdx_st, cdx_age,
                       tok_k, cost_c, am, cm, hd);
        return true;
    }
    case WIRE_CMD_AI_QUOTA: {
        uint32_t slot = 0, prov = 0;
        int64_t rem = -1, pace = -1;
        char rst[40], label[48];
        if (ch != WIRE_CMD_AI_QUOTA_CHANNEL || !x5_next_u32(&f, &slot) || slot >= AI_QUOTA_SLOTS ||
            !x5_next_u32(&f, &prov) || !x5_next_i64(&f, &rem) || !x5_next_i64(&f, &pace) ||
            rem < INT8_MIN || rem > INT8_MAX || pace < INT8_MIN || pace > INT8_MAX ||
            !x5_next_str(&f, rst, sizeof(rst), NULL) ||
            !x5_next_str(&f, label, sizeof(label), NULL) || !x5_done(&f)) return false;
        exec_ai_quota((uint8_t)slot, (uint8_t)prov, (int8_t)rem, (int8_t)pace, rst, label);
        return true;
    }
    case WIRE_CMD_AI_USAGE: {
        uint32_t per = 0;
        if (ch != WIRE_CMD_AI_USAGE_CHANNEL || !x5_next_u32(&f, &per) || per >= AI_PERIOD_COUNT)
            return false;
        if (f.rem == 3 && f.p[0] == 2 && f.p[1] == 'N' && f.p[2] == 'A') {
            exec_ai_usage_na((uint8_t)per);
            return true;
        }
        uint64_t tot = 0, agy = 0, cdx = 0, inp = 0, cac = 0, outp = 0;
        uint32_t sess = 0, cost = 0, saved = 0;
        if (!x5_next_u64(&f, &tot) || !x5_next_u64(&f, &agy) || !x5_next_u64(&f, &cdx) ||
            !x5_next_u64(&f, &inp) || !x5_next_u64(&f, &cac) || !x5_next_u64(&f, &outp) ||
            !x5_next_u32(&f, &sess) || !x5_next_u32(&f, &cost) || !x5_next_u32(&f, &saved) ||
            !x5_done(&f)) return false;
        exec_ai_usage((uint8_t)per, tot, agy, cdx, inp, cac, outp, sess, cost, saved);
        return true;
    }
    case WIRE_CMD_AI_MODEL: {
        uint32_t idx = 0, prov = 0, cost = 0, pct = 0;
        uint64_t tok = 0;
        char name[64];
        if (ch != WIRE_CMD_AI_MODEL_CHANNEL || !x5_next_u32(&f, &idx) || idx >= AI_MODEL_SLOTS ||
            !x5_next_u32(&f, &prov) || !x5_next_u64(&f, &tok) ||
            !x5_next_u32(&f, &cost) || !x5_next_u32(&f, &pct) ||
            !x5_next_str(&f, name, sizeof(name), NULL) || !x5_done(&f)) return false;
        exec_ai_model((uint8_t)idx, (uint8_t)prov, tok, cost, (uint8_t)pct, name);
        return true;
    }
    case WIRE_CMD_AI_HIST: {
        if (ch != WIRE_CMD_AI_HIST_CHANNEL) return false;
        if (f.rem == 3 && f.p[0] == 2 && f.p[1] == 'N' && f.p[2] == 'A') {
            exec_ai_hist_na();
            return true;
        }
        const char *s_agy = NULL, *s_cdx = NULL, *s_heat = NULL;
        size_t l_agy = 0, l_cdx = 0, l_heat = 0;
        uint8_t agy[AI_CURVE_DAYS], cdx[AI_CURVE_DAYS], heat[AI_HEAT_DAYS];
        char m0[20], m1[20], m2[20], m3[20];
        if (!x5_next_raw_slice(&f, &s_agy, &l_agy) || !parse_b36_array(s_agy, l_agy, agy, AI_CURVE_DAYS) ||
            !x5_next_raw_slice(&f, &s_cdx, &l_cdx) || !parse_b36_array(s_cdx, l_cdx, cdx, AI_CURVE_DAYS) ||
            !x5_next_raw_slice(&f, &s_heat, &l_heat) || !parse_heat_array(s_heat, l_heat, heat, AI_HEAT_DAYS) ||
            !x5_next_str(&f, m0, sizeof(m0), NULL) || !x5_next_str(&f, m1, sizeof(m1), NULL) ||
            !x5_next_str(&f, m2, sizeof(m2), NULL) || !x5_next_str(&f, m3, sizeof(m3), NULL) ||
            !x5_done(&f)) return false;
        exec_ai_hist(agy, cdx, heat, m0, m1, m2, m3);
        return true;
    }
    case WIRE_CMD_GAL_LIST:
        if (ch != WIRE_CMD_GAL_LIST_CHANNEL || !x5_done(&f)) return false;
        gallery_store_list();
        return true;
    case WIRE_CMD_GAL_CLEAR:
        if (ch != WIRE_CMD_GAL_CLEAR_CHANNEL || !x5_done(&f)) return false;
        gallery_store_clear_all();
        return true;
    case WIRE_CMD_GAL_DEL: {
        uint32_t slot = 0;
        if (ch != WIRE_CMD_GAL_DEL_CHANNEL || !x5_next_u32(&f, &slot) ||
            slot >= GALLERY_MAX_SLOTS || !x5_done(&f)) return false;
        gallery_store_delete_slot((uint8_t)slot);
        return true;
    }
    case WIRE_CMD_CLIP_DEL:
        if (ch != WIRE_CMD_CLIP_DEL_CHANNEL || !x5_done(&f)) return false;
        gallery_store_delete_slot(GALLERY_CLIP_SLOT);
        return true;
    case WIRE_CMD_GAL_PUT: {
        uint32_t slot = 0, sz = 0;
        char sha[72];
        if (ch != WIRE_CMD_GAL_PUT_CHANNEL || !x5_next_u32(&f, &slot) || slot >= GALLERY_MAX_SLOTS ||
            !x5_next_u32(&f, &sz) || sz == 0 || !x5_next_str(&f, sha, sizeof(sha), NULL) ||
            !x5_done(&f)) return false;
        exec_gal_put((uint8_t)slot, sz, sha);
        return true;
    }
    case WIRE_CMD_CLIP_PUT: {
        uint32_t sz = 0;
        char sha[72];
        if (ch != WIRE_CMD_CLIP_PUT_CHANNEL || !x5_next_u32(&f, &sz) || sz == 0 ||
            !x5_next_str(&f, sha, sizeof(sha), NULL) || !x5_done(&f)) return false;
        exec_gal_put(GALLERY_CLIP_SLOT, sz, sha);
        return true;
    }
    case WIRE_CMD_GAL_SHOW: {
        uint32_t slot = 0;
        if (ch != WIRE_CMD_GAL_SHOW_CHANNEL || !x5_next_u32(&f, &slot) || !x5_done(&f) ||
            (slot >= GALLERY_MAX_SLOTS && slot != WIRE_GALLERY_CLOCK_SLOT && slot != GALLERY_CLIP_SLOT))
            return false;
        ui_manager_notify_poster_uploaded((uint8_t)slot);
        return true;
    }
    case WIRE_CMD_OTA_BEGIN: {
        uint32_t sz = 0;
        char sha[72];
        if (ch != WIRE_CMD_OTA_BEGIN_CHANNEL || !x5_next_u32(&f, &sz) || sz == 0 ||
            !x5_next_str(&f, sha, sizeof(sha), NULL) || !x5_done(&f)) return false;
        exec_ota_begin(sz, sha);
        return true;
    }
    case WIRE_CMD_PERF:
        if (ch != WIRE_CMD_PERF_CHANNEL || !x5_done(&f)) return false;
        exec_perf();
        return true;
    default:
        return false;
    }
}

static bool route_binary(const uint8_t *frame)
{
    const uint8_t ch = frame[3];
    const uint16_t kind = wire_u16(frame + 4);
    const uint32_t seq = wire_u32(frame + 8);
    const uint32_t n = wire_u32(frame + 12);
    const uint8_t *p = frame + 16;
    if (kind >= WIRE_GALLERY_DATA) {
        return route_extended(ch, kind, seq, p, n);
    }
    switch (kind) {
    case WIRE_HEARTBEAT:
        if (ch != WIRE_HEARTBEAT_CHANNEL || n != WIRE_HEARTBEAT_SIZE) return false;
        if (s_cbs.on_live_rx) s_cbs.on_live_rx();
        return true;
    case WIRE_SCENE: {
        if (ch != WIRE_SCENE_CHANNEL || n != WIRE_SCENE_SIZE || seq == 0) return false;
        const wire_scene_t t = wire_decode_scene(p);
        if (t.preferred >= 5 || t.mode >= 5 || t.face >= 4 || t.dim > 1) return false;
        ui_manager_request_scene(seq, t.preferred, t.mode, t.face, t.dim != 0);
        return true;
    }
    case WIRE_TELEMETRY: {
        if (ch != WIRE_TELEMETRY_CHANNEL || n != WIRE_TELEMETRY_SIZE) return false;
        const wire_telemetry_t t = wire_decode_telemetry(p);
        if (t.valid > TEL_ALL) return false;
        const telemetry_metrics_t m = {
            .valid = t.valid,
            .cpu_usage = t.cpu_usage,
            .cpu_temp = t.cpu_temp,
            .cpu_clock_mhz = t.cpu_clock_mhz,
            .cpu_power_w = t.cpu_power_w,
            .gpu_usage = t.gpu_usage,
            .gpu_temp = t.gpu_temp,
            .gpu_clock_mhz = t.gpu_clock_mhz,
            .gpu_power_w = t.gpu_power_w,
            .vram_used_gb = t.vram_used_gb,
            .vram_total_gb = t.vram_total_gb,
            .ram_used_gb = t.ram_used_gb,
            .ram_total_gb = t.ram_total_gb,
            .fps = t.fps,
            .fps_1p_low = t.fps_1p_low,
        };
        for (size_t i = 2; i < n; i += 4) {
            float value;
            memcpy(&value, p + i, 4);
            if (!isfinite(value) || value < 0 || value > 1000000) return false;
        }
        telemetry_store_push_live(&m);
        if (s_cbs.on_live_rx) s_cbs.on_live_rx();
        return true;
    }
    case WIRE_ARTWORK: {
        if (ch != WIRE_ARTWORK_CHANNEL || n <= WIRE_ARTWORK_SIZE) return false;
        const wire_artwork_t a = wire_decode_artwork(p);
        const uint32_t bytes = n - WIRE_ARTWORK_SIZE;
        if (!audio_store_chunk(seq, a.total, a.offset, a.width, a.height,
                               p + WIRE_ARTWORK_SIZE, bytes)) return false;
        if (a.offset + bytes == a.total) {
            usb_link_emit_asset_ok(seq);
        }
        return true;
    }
    default: return false;
    }
}

void protocol_init(const protocol_callbacks_t *cbs)
{
    if (cbs != NULL) {
        s_cbs = *cbs;
    }
    s_pos = 0;
}

void protocol_feed_bytes(const uint8_t *data, size_t len)
{
    if (s_binary.active && esp_timer_get_time() - s_binary_start > 500000) s_binary.active = false;
    for (size_t i = 0; i < len; i++) {
        const uint8_t b = data[i];
        if (b == 254) {
            s_binary_start = esp_timer_get_time();
            s_pos = 0;
        }
        const wire_result_t result = wire_feed(&s_binary, b);
        if (result != WIRE_TEXT) {
            if (result == WIRE_BAD || (result == WIRE_DONE && !route_binary(s_binary.data)))
                telemetry_store_record_rx_error();
            continue;
        }
        const char ch = (char)b;
        if (ch == '\r') continue;
        if (ch == '\n') {
            if (s_pos > 0) {
                s_line[s_pos] = '\0';
                handle_line(s_line);
                s_pos = 0;
            }
            continue;
        }
        if (ch == '$') s_pos = 0;
        if (s_pos < LINE_BUF_MAX - 1) {
            s_line[s_pos++] = ch;
        } else {
            s_pos = 0;
            telemetry_store_record_rx_error();
        }
    }
}
