// -*- coding: utf-8 -*-
#include "audio_store.h"

#include <math.h>
#include <string.h>

#include "esp_heap_caps.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/portmacro.h"
#include "freertos/semphr.h"

#define AUDIO_LIVE_TIMEOUT_MS 1500U
#define LOCAL_VOL_HOLD_US     400000LL

static portMUX_TYPE s_lock = portMUX_INITIALIZER_UNLOCKED;
static StaticSemaphore_t s_asset_lock_buf;
static SemaphoreHandle_t s_asset_lock = NULL;
static audio_snapshot_t s_snap = {0};
static float s_target_bands[AUDIO_BAND_COUNT] = {0};
static float s_target_vu_l = 0.0f;
static float s_target_vu_r = 0.0f;
static float s_peak_hold_t[AUDIO_BAND_COUNT] = {0};
static float s_vu_hold_l = 0.0f;
static float s_vu_hold_r = 0.0f;
static int64_t s_last_spec_us = 0;
static int64_t s_local_vol_until_us = 0;
static float s_demo_t = 0.0f;

// PSRAM 媒体二进制缓冲：接收中转区 + 已提交专辑封面 JPEG + 已提交 CJK A4 位图
static uint8_t *s_rx_stage = NULL;
static uint8_t *s_art_jpg = NULL;
static size_t s_art_jpg_len = 0;
static uint8_t *s_np_a4 = NULL;
static uint16_t s_np_w = AUDIO_NP_BMP_W;
static uint16_t s_np_h = AUDIO_NP_BMP_H;

static uint32_t s_rx_need = 0;
static uint32_t s_transfer_id;
static uint32_t s_rx_have = 0;
static uint16_t s_rx_w = 0;
static uint16_t s_rx_h = 0;

static bool ensure_psram_buffers(void)
{
    if (s_rx_stage == NULL) {
        s_rx_stage = (uint8_t *)heap_caps_malloc(AUDIO_ART_MAX_BYTES, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    }
    if (s_art_jpg == NULL) {
        s_art_jpg = (uint8_t *)heap_caps_malloc(AUDIO_ART_MAX_BYTES, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    }
    if (s_np_a4 == NULL) {
        s_np_a4 = (uint8_t *)heap_caps_malloc(AUDIO_NP_BMP_A4_BYTES, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    }
    return (s_rx_stage != NULL && s_art_jpg != NULL && s_np_a4 != NULL);
}

static void copy_str_safe(char *dst, size_t dst_sz, const char *src, const char *fallback)
{
    if (dst_sz == 0) {
        return;
    }
    const char *use = (src != NULL && src[0] != '\0') ? src : fallback;
    if (use == NULL) {
        dst[0] = '\0';
        return;
    }
    size_t n = strlen(use);
    if (n >= dst_sz) {
        n = dst_sz - 1;
    }
    memcpy(dst, use, n);
    dst[n] = '\0';
}

static inline float clamp01(float v)
{
    return v < 0.0f ? 0.0f : (v > 1.0f ? 1.0f : v);
}

void audio_store_init(void)
{
    if (s_asset_lock == NULL) {
        s_asset_lock = xSemaphoreCreateMutexStatic(&s_asset_lock_buf);
    }
    (void)ensure_psram_buffers();

    portENTER_CRITICAL(&s_lock);
    memset(&s_snap, 0, sizeof(s_snap));
    memset(s_target_bands, 0, sizeof(s_target_bands));
    memset(s_peak_hold_t, 0, sizeof(s_peak_hold_t));
    s_target_vu_l = 0.0f;
    s_target_vu_r = 0.0f;
    s_vu_hold_l = 0.0f;
    s_vu_hold_r = 0.0f;
    s_last_spec_us = 0;
    s_local_vol_until_us = 0;
    s_demo_t = 0.0f;
    s_art_jpg_len = 0;
    s_np_w = AUDIO_NP_BMP_W;
    s_np_h = AUDIO_NP_BMP_H;

    s_snap.volume_pct = 50;
    copy_str_safe(s_snap.title, sizeof(s_snap.title), NULL, "AUDIO STANDBY");
    copy_str_safe(s_snap.artist, sizeof(s_snap.artist), NULL, "PLAY MEDIA ON PC");
    copy_str_safe(s_snap.source, sizeof(s_snap.source), NULL, "WASAPI");
    s_snap.media_version = 1;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_push_spectrum(const uint8_t bands_0_35[AUDIO_BAND_COUNT],
                               uint8_t peak_l_0_100, uint8_t peak_r_0_100,
                               uint8_t vol_0_100, bool muted)
{
    if (bands_0_35 == NULL) {
        return;
    }
    const int64_t now = esp_timer_get_time();
    portENTER_CRITICAL(&s_lock);
    for (int i = 0; i < AUDIO_BAND_COUNT; i++) {
        uint8_t b = bands_0_35[i];
        if (b > 35U) b = 35U;
        s_target_bands[i] = (float)b / 35.0f;
    }
    s_target_vu_l = clamp01((float)peak_l_0_100 / 100.0f);
    s_target_vu_r = clamp01((float)peak_r_0_100 / 100.0f);
    if (now >= s_local_vol_until_us) {
        s_snap.volume_pct = vol_0_100 > 100U ? 100U : vol_0_100;
        s_snap.muted = muted;
    }
    s_snap.live = true;
    s_last_spec_us = now;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_push_media(bool playing, uint32_t pos_sec, uint32_t dur_sec,
                            const char *title, const char *artist, const char *source)
{
    portENTER_CRITICAL(&s_lock);
    s_snap.playing = playing;
    s_snap.pos_sec = pos_sec;
    s_snap.dur_sec = dur_sec;
    copy_str_safe(s_snap.title, sizeof(s_snap.title), title, playing ? "NOW PLAYING" : "AUDIO STANDBY");
    copy_str_safe(s_snap.artist, sizeof(s_snap.artist), artist, "SYSTEM AUDIO");
    copy_str_safe(s_snap.source, sizeof(s_snap.source), source, "WASAPI");
    s_snap.media_version++;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_set_local_volume(uint8_t vol_0_100)
{
    const int64_t now = esp_timer_get_time();
    portENTER_CRITICAL(&s_lock);
    s_snap.volume_pct = vol_0_100 > 100U ? 100U : vol_0_100;
    if (vol_0_100 > 0) {
        s_snap.muted = false;
    }
    s_local_vol_until_us = now + LOCAL_VOL_HOLD_US;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_toggle_local_mute(void)
{
    const int64_t now = esp_timer_get_time();
    portENTER_CRITICAL(&s_lock);
    s_snap.muted = !s_snap.muted;
    s_local_vol_until_us = now + LOCAL_VOL_HOLD_US;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_toggle_local_play(void)
{
    portENTER_CRITICAL(&s_lock);
    s_snap.playing = !s_snap.playing;
    s_snap.media_version++;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_clear_art(void)
{
    if (s_asset_lock != NULL) xSemaphoreTake(s_asset_lock, portMAX_DELAY);
    s_art_jpg_len = 0;
    portENTER_CRITICAL(&s_lock);
    s_snap.has_art = false;
    s_snap.art_version++;
    portEXIT_CRITICAL(&s_lock);
    if (s_asset_lock != NULL) xSemaphoreGive(s_asset_lock);
}

void audio_store_clear_np_bmp(void)
{
    if (s_asset_lock != NULL) xSemaphoreTake(s_asset_lock, portMAX_DELAY);
    portENTER_CRITICAL(&s_lock);
    s_snap.has_np_bmp = false;
    s_snap.np_bmp_version++;
    portEXIT_CRITICAL(&s_lock);
    if (s_asset_lock != NULL) xSemaphoreGive(s_asset_lock);
}

// The USB task is the only staging writer. In B5, receiving a partial
// asset does not change CDC into raw mode, so controls remain routable.
bool audio_store_chunk(uint32_t id, uint32_t total, uint32_t offset,
                       uint16_t w, uint16_t h, const uint8_t *data, size_t len)
{
    const bool art = w == 0 && h == 0;
    if (!id || !len || offset >= total || len > total - offset) return false;
    if (art) {
        if (total < 128 || total > AUDIO_ART_MAX_BYTES) return false;
    } else if (!w || !h || w > AUDIO_NP_BMP_W || h > AUDIO_NP_BMP_H ||
               (w & 1U) || total != ((uint32_t)w * h) / 2) return false;
    if (offset == 0) {
        if (!ensure_psram_buffers()) return false;
        s_transfer_id = id;
        s_rx_need = total;
        s_rx_have = 0;
        s_rx_w = w;
        s_rx_h = h;
    }
    if (id != s_transfer_id || s_rx_have != offset || total != s_rx_need ||
        w != s_rx_w || h != s_rx_h) return false;
    memcpy(s_rx_stage + offset, data, len);
    s_rx_have += len;
    if (s_rx_have == total) {
        s_transfer_id = 0;
        if (s_asset_lock != NULL) xSemaphoreTake(s_asset_lock, portMAX_DELAY);
        if (art) {
            uint8_t *old = s_art_jpg;
            s_art_jpg = s_rx_stage;
            s_rx_stage = old;
            s_art_jpg_len = total;
            portENTER_CRITICAL(&s_lock);
            s_snap.has_art = true;
            s_snap.art_version++;
            portEXIT_CRITICAL(&s_lock);
        } else {
            memcpy(s_np_a4, s_rx_stage, total);
            s_np_w = w;
            s_np_h = h;
            portENTER_CRITICAL(&s_lock);
            s_snap.has_np_bmp = true;
            s_snap.np_bmp_version++;
            portEXIT_CRITICAL(&s_lock);
        }
        if (s_asset_lock != NULL) xSemaphoreGive(s_asset_lock);
    }
    return true;
}

bool audio_store_copy_art_jpeg(uint8_t *dst, size_t cap, size_t *out_len, uint32_t *out_ver)
{
    if (dst == NULL || out_len == NULL || s_asset_lock == NULL) {
        return false;
    }
    bool ok = false;
    xSemaphoreTake(s_asset_lock, portMAX_DELAY);
    portENTER_CRITICAL(&s_lock);
    const bool has = s_snap.has_art;
    const uint32_t ver = s_snap.art_version;
    portEXIT_CRITICAL(&s_lock);
    if (has && s_art_jpg != NULL && s_art_jpg_len > 0 && s_art_jpg_len <= cap) {
        memcpy(dst, s_art_jpg, s_art_jpg_len);
        *out_len = s_art_jpg_len;
        if (out_ver != NULL) *out_ver = ver;
        ok = true;
    }
    xSemaphoreGive(s_asset_lock);
    return ok;
}

bool audio_store_build_np_bmp_a8(uint8_t *out_a8, size_t cap, lv_image_dsc_t *out_dsc, uint32_t *out_ver)
{
    if (out_a8 == NULL || out_dsc == NULL || s_asset_lock == NULL) {
        return false;
    }
    xSemaphoreTake(s_asset_lock, portMAX_DELAY);
    portENTER_CRITICAL(&s_lock);
    bool has = s_snap.has_np_bmp;
    const uint32_t ver = s_snap.np_bmp_version;
    portEXIT_CRITICAL(&s_lock);
    const uint16_t w = s_np_w;
    const uint16_t h = s_np_h;
    const size_t pixels = (size_t)w * (size_t)h;
    if (has && s_np_a4 != NULL && pixels > 0 && pixels <= cap && (pixels / 2U) <= AUDIO_NP_BMP_A4_BYTES) {
        memcpy(out_a8, s_np_a4, pixels / 2U);
    } else {
        has = false;
    }
    xSemaphoreGive(s_asset_lock);
    if (!has) return false;
    // Expand backwards in-place, outside the critical section.
    for (size_t i = pixels / 2U; i > 0; i--) {
        const uint8_t b = out_a8[i - 1];
        out_a8[2 * i - 2] = (b >> 4) * 17U;
        out_a8[2 * i - 1] = (b & 15U) * 17U;
    }

    memset(out_dsc, 0, sizeof(*out_dsc));
    out_dsc->header.magic = LV_IMAGE_HEADER_MAGIC;
    out_dsc->header.cf = LV_COLOR_FORMAT_A8;
    out_dsc->header.w = w;
    out_dsc->header.h = h;
    out_dsc->header.stride = w;
    out_dsc->data_size = (uint32_t)w * (uint32_t)h;
    out_dsc->data = out_a8;
    if (out_ver != NULL) *out_ver = ver;
    return true;
}

void audio_store_tick(float dt_sec, bool demo_mode)
{
    if (dt_sec <= 0.0f || dt_sec > 0.25f) {
        dt_sec = 0.0167f;
    }
    const int64_t now = esp_timer_get_time();
    const float attack = 1.0f - expf(-dt_sec / 0.022f);
    const float decay = 1.0f - expf(-dt_sec / 0.115f);
    const float vu_attack = 1.0f - expf(-dt_sec / 0.025f);
    const float vu_decay = 1.0f - expf(-dt_sec / 0.160f);

    float targets[AUDIO_BAND_COUNT];
    float bands[AUDIO_BAND_COUNT];
    float peaks[AUDIO_BAND_COUNT];
    float hold_t[AUDIO_BAND_COUNT];
    float tgt_l, tgt_r, vu_l, vu_r, peak_l, peak_r, vu_hold_l, vu_hold_r, demo_t;
    int64_t last_spec_us;

    portENTER_CRITICAL(&s_lock);
    s_demo_t += dt_sec;
    demo_t = s_demo_t;
    last_spec_us = s_last_spec_us;
    memcpy(targets, s_target_bands, sizeof(targets));
    memcpy(bands, s_snap.bands, sizeof(bands));
    memcpy(peaks, s_snap.peaks, sizeof(peaks));
    memcpy(hold_t, s_peak_hold_t, sizeof(hold_t));
    tgt_l = s_target_vu_l;
    tgt_r = s_target_vu_r;
    vu_l = s_snap.vu_l;
    vu_r = s_snap.vu_r;
    peak_l = s_snap.peak_l;
    peak_r = s_snap.peak_r;
    vu_hold_l = s_vu_hold_l;
    vu_hold_r = s_vu_hold_r;
    portEXIT_CRITICAL(&s_lock);

    const uint32_t age_ms = (last_spec_us > 0 && now >= last_spec_us)
                                ? (uint32_t)((now - last_spec_us) / 1000LL)
                                : 0U;
    const bool has_live_recent = (last_spec_us > 0) && (age_ms <= AUDIO_LIVE_TIMEOUT_MS);

    if (!has_live_recent) {
        if (demo_mode) {
            const float beat = 0.55f + 0.45f * powf(0.5f + 0.5f * sinf(demo_t * 6.2f), 2.0f);
            for (int i = 0; i < AUDIO_BAND_COUNT; i++) {
                const float x = (float)i / (float)(AUDIO_BAND_COUNT - 1);
                const float env = expf(-x * 1.15f) * 0.72f + 0.28f * sinf(x * 3.14159f);
                const float mod = 0.52f + 0.48f * sinf(demo_t * (3.1f + (float)i * 0.29f) + (float)i * 0.65f);
                targets[i] = clamp01(env * mod * beat * 1.12f);
            }
            tgt_l = clamp01(0.28f + 0.56f * beat * (0.75f + 0.25f * sinf(demo_t * 4.7f)));
            tgt_r = clamp01(0.26f + 0.56f * beat * (0.75f + 0.25f * cosf(demo_t * 4.3f)));
        } else {
            memset(targets, 0, sizeof(targets));
            tgt_l = 0.0f;
            tgt_r = 0.0f;
        }
    }

    for (int i = 0; i < AUDIO_BAND_COUNT; i++) {
        const float tgt = targets[i];
        float cur = bands[i];
        cur += (tgt - cur) * ((tgt > cur) ? attack : decay);
        if (cur < 0.004f) cur = 0.0f;
        bands[i] = cur;

        if (cur >= peaks[i]) {
            peaks[i] = cur;
            hold_t[i] = 0.28f;
        } else if (hold_t[i] > 0.0f) {
            hold_t[i] -= dt_sec;
        } else {
            peaks[i] -= dt_sec * 0.78f;
            if (peaks[i] < cur) {
                peaks[i] = cur;
            }
        }
    }

    vu_l += (tgt_l - vu_l) * ((tgt_l > vu_l) ? vu_attack : vu_decay);
    vu_r += (tgt_r - vu_r) * ((tgt_r > vu_r) ? vu_attack : vu_decay);
    if (vu_l < 0.003f) vu_l = 0.0f;
    if (vu_r < 0.003f) vu_r = 0.0f;

    if (vu_l >= peak_l) {
        peak_l = vu_l;
        vu_hold_l = 0.42f;
    } else if (vu_hold_l > 0.0f) {
        vu_hold_l -= dt_sec;
    } else {
        peak_l -= dt_sec * 0.55f;
        if (peak_l < vu_l) peak_l = vu_l;
    }

    if (vu_r >= peak_r) {
        peak_r = vu_r;
        vu_hold_r = 0.42f;
    } else if (vu_hold_r > 0.0f) {
        vu_hold_r -= dt_sec;
    } else {
        peak_r -= dt_sec * 0.55f;
        if (peak_r < vu_r) peak_r = vu_r;
    }

    portENTER_CRITICAL(&s_lock);
    if (s_last_spec_us == last_spec_us) {
        s_snap.live = has_live_recent;
        s_snap.age_ms = age_ms;
        if (!has_live_recent) {
            memcpy(s_target_bands, targets, sizeof(s_target_bands));
            s_target_vu_l = tgt_l;
            s_target_vu_r = tgt_r;
        }
    }
    memcpy(s_snap.bands, bands, sizeof(s_snap.bands));
    memcpy(s_snap.peaks, peaks, sizeof(s_snap.peaks));
    memcpy(s_peak_hold_t, hold_t, sizeof(s_peak_hold_t));
    s_snap.vu_l = vu_l;
    s_snap.vu_r = vu_r;
    s_snap.peak_l = peak_l;
    s_snap.peak_r = peak_r;
    s_vu_hold_l = vu_hold_l;
    s_vu_hold_r = vu_hold_r;
    portEXIT_CRITICAL(&s_lock);
}

void audio_store_get_snapshot(audio_snapshot_t *out_snap)
{
    if (out_snap == NULL) {
        return;
    }
    portENTER_CRITICAL(&s_lock);
    *out_snap = s_snap;
    portEXIT_CRITICAL(&s_lock);
}
