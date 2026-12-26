// Interactive simulator device implementations for gallery_store.h and audio_store.h.
// Completely isolated from offline screenshot benchmarks (tests/simulator/devices.c).
#include "live_devices.h"
#include "core/audio_store.h"
#include "core/gallery_store.h"
#include "ui/ui_theme.h"

#include <math.h>
#include <string.h>

// ============================================================================
// RGB565 & A8 procedural helpers (double-buffered; never overwrite LVGL front)
// ============================================================================

static inline uint16_t rgb565(uint8_t r, uint8_t g, uint8_t b)
{
    return (uint16_t)(((uint16_t)(r & 0xF8U) << 8) |
                      ((uint16_t)(g & 0xFCU) << 3) |
                      ((uint16_t)(b >> 3)));
}

// Minimal 5x7 uppercase bitmap font for crisp A8 title rendering
static void glyph_5x7(char ch, uint8_t rows[7])
{
    static const uint8_t blank[7] = {0};
    if (ch >= 'a' && ch <= 'z') ch = (char)(ch - 'a' + 'A');
    const uint8_t *src = blank;
    static const uint8_t g_A[7] = {0x0E,0x11,0x11,0x1F,0x11,0x11,0x11};
    static const uint8_t g_B[7] = {0x1E,0x11,0x11,0x1E,0x11,0x11,0x1E};
    static const uint8_t g_C[7] = {0x0E,0x11,0x10,0x10,0x10,0x11,0x0E};
    static const uint8_t g_D[7] = {0x1C,0x12,0x11,0x11,0x11,0x12,0x1C};
    static const uint8_t g_E[7] = {0x1F,0x10,0x10,0x1E,0x10,0x10,0x1F};
    static const uint8_t g_F[7] = {0x1F,0x10,0x10,0x1E,0x10,0x10,0x10};
    static const uint8_t g_G[7] = {0x0E,0x11,0x10,0x17,0x11,0x11,0x0E};
    static const uint8_t g_H[7] = {0x11,0x11,0x11,0x1F,0x11,0x11,0x11};
    static const uint8_t g_I[7] = {0x0E,0x04,0x04,0x04,0x04,0x04,0x0E};
    static const uint8_t g_K[7] = {0x11,0x12,0x14,0x18,0x14,0x12,0x11};
    static const uint8_t g_L[7] = {0x10,0x10,0x10,0x10,0x10,0x10,0x1F};
    static const uint8_t g_M[7] = {0x11,0x1B,0x15,0x11,0x11,0x11,0x11};
    static const uint8_t g_N[7] = {0x11,0x19,0x15,0x13,0x11,0x11,0x11};
    static const uint8_t g_O[7] = {0x0E,0x11,0x11,0x11,0x11,0x11,0x0E};
    static const uint8_t g_P[7] = {0x1E,0x11,0x11,0x1E,0x10,0x10,0x10};
    static const uint8_t g_R[7] = {0x1E,0x11,0x11,0x1E,0x14,0x12,0x11};
    static const uint8_t g_S[7] = {0x0F,0x10,0x10,0x0E,0x01,0x01,0x1E};
    static const uint8_t g_T[7] = {0x1F,0x04,0x04,0x04,0x04,0x04,0x04};
    static const uint8_t g_U[7] = {0x11,0x11,0x11,0x11,0x11,0x11,0x0E};
    static const uint8_t g_V[7] = {0x11,0x11,0x11,0x11,0x11,0x0A,0x04};
    static const uint8_t g_W[7] = {0x11,0x11,0x11,0x15,0x15,0x1B,0x11};
    static const uint8_t g_Y[7] = {0x11,0x11,0x0A,0x04,0x04,0x04,0x04};
    static const uint8_t g_0[7] = {0x0E,0x11,0x13,0x15,0x19,0x11,0x0E};
    static const uint8_t g_9[7] = {0x0E,0x11,0x11,0x0F,0x01,0x01,0x0E};
    static const uint8_t g_dot[7] = {0x00,0x00,0x00,0x04,0x00,0x00,0x00};
    switch (ch) {
    case 'A': src = g_A; break; case 'B': src = g_B; break; case 'C': src = g_C; break;
    case 'D': src = g_D; break; case 'E': src = g_E; break; case 'F': src = g_F; break;
    case 'G': src = g_G; break; case 'H': src = g_H; break; case 'I': src = g_I; break;
    case 'K': src = g_K; break; case 'L': src = g_L; break; case 'M': src = g_M; break;
    case 'N': src = g_N; break; case 'O': src = g_O; break; case 'P': src = g_P; break;
    case 'R': src = g_R; break; case 'S': src = g_S; break; case 'T': src = g_T; break;
    case 'U': src = g_U; break; case 'V': src = g_V; break; case 'W': src = g_W; break;
    case 'Y': src = g_Y; break; case '0': src = g_0; break; case '9': src = g_9; break;
    case '-': case '.': src = g_dot; break;
    default: break;
    }
    memcpy(rows, src, 7);
}

static void draw_text_a8(uint8_t *buf, uint16_t w, uint16_t h,
                         int x0, int y0, int scale, uint8_t alpha, const char *text)
{
    int cx = x0;
    for (const char *p = text; *p != '\0'; p++) {
        uint8_t rows[7];
        glyph_5x7(*p, rows);
        for (int ry = 0; ry < 7; ry++) {
            for (int rx = 0; rx < 5; rx++) {
                if ((rows[ry] & (1U << (4 - rx))) == 0) continue;
                for (int sy = 0; sy < scale; sy++) {
                    int py = y0 + ry * scale + sy;
                    if (py < 0 || py >= (int)h) continue;
                    for (int sx = 0; sx < scale; sx++) {
                        int px = cx + rx * scale + sx;
                        if (px >= 0 && px < (int)w) buf[py * w + px] = alpha;
                    }
                }
            }
        }
        cx += 6 * scale;
        if (cx >= (int)w) break;
    }
}

// ============================================================================
// Simulated Gallery Store (double-buffered 432x1840 RGB565 static + live clip)
// ============================================================================

#define LIVE_GAL_W        432
#define LIVE_GAL_H        1840
#define LIVE_CLIP_FRAMES  24U
#define LIVE_CLIP_FPS     12U

static uint16_t s_gal_buf[2][LIVE_GAL_W * LIVE_GAL_H];
static uint8_t s_gal_front = 0;
static gallery_info_t s_gal_info;
static bool s_gal_req_pending = false;
static uint8_t s_gal_req_slot = 0;
static uint32_t s_gal_req_ready_ms = 0;

static void render_static_poster(uint16_t *dst, uint8_t slot)
{
    // Three distinct Swiss / Braun / Matrix architectural poster compositions
    for (int y = 0; y < LIVE_GAL_H; y++) {
        for (int x = 0; x < LIVE_GAL_W; x++) {
            uint8_t r = 10, g = 11, b = 14;
            if (slot % 3 == 0) {
                // Slot 0: Swiss Grid + Leica Red Disc
                int dx = x - 220;
                int dy = y - 640;
                int d2 = dx * dx + dy * dy;
                if (d2 < 145 * 145) {
                    r = 229; g = 37; b = 33;
                } else if ((x % 44) == 0 || (y % 44) == 0) {
                    r = 34; g = 34; b = 40;
                } else if (y > 1100 && y < 1380 && x > 48 && x < 392) {
                    r = 242; g = 242; b = 238;
                } else {
                    r = 12; g = 12; b = 15;
                }
            } else if (slot % 3 == 1) {
                // Slot 1: Braun Industrial Warm Amber Horizon
                int band = (y * 255) / LIVE_GAL_H;
                r = (uint8_t)(20 + band / 3);
                g = (uint8_t)(24 + band / 5);
                b = (uint8_t)(30 + band / 6);
                if (y > 760 && y < 860) {
                    r = 245; g = 158; b = 11;
                } else if (y > 880 && y < 910 && x > 40 && x < 400) {
                    r = 245; g = 245; b = 243;
                } else if ((x % 22) == 0 && y > 960) {
                    r = 66; g = 68; b = 74;
                }
            } else {
                // Slot 2: Cobalt / Cyan Precision Meridian
                int dx = x - 220;
                int dy = y - 920;
                int d2 = dx * dx + dy * dy;
                if (d2 > 130 * 130 && d2 < 150 * 150) {
                    r = 56; g = 189; b = 248;
                } else if (d2 < 46 * 46) {
                    r = 245; g = 245; b = 243;
                } else if (((x + y) % 64) < 3) {
                    r = 24; g = 60; b = 88;
                } else {
                    r = 8; g = 14; b = 22;
                }
            }
            dst[y * LIVE_GAL_W + x] = rgb565(r, g, b);
        }
    }
}

static void render_clip_frame(uint16_t *dst, uint16_t frame_idx)
{
    const float phase = ((float)(frame_idx % LIVE_CLIP_FRAMES) / (float)LIVE_CLIP_FRAMES) * 6.2831853f;
    const int bar_y = 260 + (int)(sinf(phase) * 180.0f) + 520;
    const int ring_r = 95 + (int)(cosf(phase) * 38.0f);
    const int r_in2 = (ring_r - 12) * (ring_r - 12);
    const int r_out2 = ring_r * ring_r;

    for (int y = 0; y < LIVE_GAL_H; y++) {
        const int dy = y - 920;
        const bool in_band = (y >= bar_y && y < bar_y + 28);
        for (int x = 0; x < LIVE_GAL_W; x++) {
            const int dx = x - 220;
            const int d2 = dx * dx + dy * dy;
            uint8_t r = 10, g = 12, b = 16;
            if (d2 >= r_in2 && d2 <= r_out2) {
                r = 229; g = 37; b = 33;
            } else if (in_band) {
                r = 56; g = 189; b = 248;
            } else if (((y + (int)frame_idx * 16) % 96) < 2) {
                r = 36; g = 38; b = 46;
            }
            dst[y * LIVE_GAL_W + x] = rgb565(r, g, b);
        }
    }
}

static void populate_gal_dsc(lv_image_dsc_t *dsc, uint8_t buf_idx)
{
    memset(dsc, 0, sizeof(*dsc));
    dsc->header.magic = LV_IMAGE_HEADER_MAGIC;
    dsc->header.cf = LV_COLOR_FORMAT_RGB565;
    dsc->header.w = LIVE_GAL_W;
    dsc->header.h = LIVE_GAL_H;
    dsc->header.stride = LIVE_GAL_W * 2U;
    dsc->data_size = (uint32_t)(LIVE_GAL_W * LIVE_GAL_H * 2U);
    dsc->data = (const uint8_t *)s_gal_buf[buf_idx];
}

void live_devices_gallery_restore(void)
{
    s_gal_info.mounted = true;
    s_gal_info.slot_mask = 0x0007U; // 3 static posters
    s_gal_info.slot_count = 3;
    s_gal_info.last_uploaded = 0;
    s_gal_info.has_clip = true;
    s_gal_info.clip_frames = LIVE_CLIP_FRAMES;
    s_gal_info.clip_fps = LIVE_CLIP_FPS;
    s_gal_info.version++;
    s_gal_req_pending = false;
}

void live_devices_gallery_clear(void)
{
    s_gal_info.mounted = true;
    s_gal_info.slot_mask = 0;
    s_gal_info.slot_count = 0;
    s_gal_info.has_clip = false;
    s_gal_info.clip_frames = 0;
    s_gal_info.clip_fps = 0;
    s_gal_info.version++;
    s_gal_req_pending = false;
}

void gallery_store_get_info(gallery_info_t *out)
{
    if (out != NULL) *out = s_gal_info;
}

void gallery_store_get_time(gallery_time_t *out)
{
    if (out == NULL) return;
    const uint32_t sec_total = 15U * 3600U + 27U * 60U + 36U + (lv_tick_get() / 1000U);
    out->synced = true;
    out->year = 2026;
    out->month = 12;
    out->day = 14;
    out->hour = (uint8_t)((sec_total / 3600U) % 24U);
    out->minute = (uint8_t)((sec_total / 60U) % 60U);
    out->second = (uint8_t)(sec_total % 60U);
    out->wday = 1;
}

bool gallery_request(uint8_t slot)
{
    if (!s_gal_info.mounted) return false;
    if (slot == GALLERY_CLIP_SLOT) {
        if (!s_gal_info.has_clip) return false;
    } else if (slot >= GALLERY_MAX_SLOTS || ((s_gal_info.slot_mask & (uint16_t)(1U << slot)) == 0)) {
        return false;
    }
    s_gal_req_slot = slot;
    s_gal_req_pending = true;
    // Simulate async decode latency so request -> poll -> publish runs realistically
    s_gal_req_ready_ms = lv_tick_get() + 25U;
    return true;
}

int gallery_take(lv_image_dsc_t *dsc, uint16_t *frames, uint16_t *fps)
{
    if (!s_gal_req_pending) return -1;
    if (lv_tick_get() < s_gal_req_ready_ms) return 0;
    s_gal_req_pending = false;

    const bool is_clip = (s_gal_req_slot == GALLERY_CLIP_SLOT);
    if (is_clip && !s_gal_info.has_clip) return -1;
    if (!is_clip && (s_gal_req_slot >= GALLERY_MAX_SLOTS ||
                     (s_gal_info.slot_mask & (uint16_t)(1U << s_gal_req_slot)) == 0)) {
        return -1;
    }

    const uint8_t back = (uint8_t)(s_gal_front ^ 1U);
    if (is_clip) {
        render_clip_frame(s_gal_buf[back], 0);
        if (frames) *frames = s_gal_info.clip_frames;
        if (fps) *fps = s_gal_info.clip_fps;
    } else {
        render_static_poster(s_gal_buf[back], s_gal_req_slot);
        if (frames) *frames = 0;
        if (fps) *fps = 0;
    }
    s_gal_front = back;
    if (dsc != NULL) populate_gal_dsc(dsc, s_gal_front);
    return 1;
}

bool gallery_clip_present(uint16_t frame_idx, lv_image_dsc_t *out_dsc)
{
    if (!s_gal_info.has_clip || s_gal_info.clip_frames == 0) return false;
    const uint8_t back = (uint8_t)(s_gal_front ^ 1U);
    render_clip_frame(s_gal_buf[back], (uint16_t)(frame_idx % s_gal_info.clip_frames));
    s_gal_front = back;
    if (out_dsc != NULL) populate_gal_dsc(out_dsc, s_gal_front);
    return true;
}

void gallery_clip_release_ram(void)
{
    s_gal_req_pending = false;
}

uint8_t *gallery_hw_jpeg_alloc_output(size_t n, size_t *cap)
{
    (void)n;
    if (cap) *cap = 0;
    return NULL;
}

bool gallery_hw_jpeg_decode_mem(const uint8_t *p, size_t n, uint8_t *buf, size_t cap,
                                uint16_t w, uint16_t h, lv_image_dsc_t *img)
{
    (void)p; (void)n; (void)buf; (void)cap; (void)w; (void)h; (void)img;
    return false;
}

// ============================================================================
// Simulated Audio Store & Double-Buffered Cover (RGB565) + Title (A8)
// ============================================================================

#define LIVE_COVER_W 144U
#define LIVE_COVER_H 144U

typedef struct {
    const char *title;
    const char *artist;
    const char *source;
    uint32_t dur_sec;
    bool has_cover;
    bool has_title_bmp;
    uint8_t cover_theme;
} sim_track_t;

static const sim_track_t s_tracks[3] = {
    { "AFTER HOURS",    "MONOLITH",        "SPOTIFY", 241, true,  true,  0 },
    { "NOCTURNE 09",    "BRAUN ATELIER",   "NETEASE", 198, true,  true,  1 },
    { "TEXT FALLBACK",  "NO COVER SAMPLE", "WASAPI",  164, false, false, 2 },
};

static bool s_playing = true;
static bool s_muted = false;
static uint8_t s_volume = 58;
static uint8_t s_track_idx = 0;
static bool s_assets_cleared = false;
static uint32_t s_media_ver = 1;
static uint32_t s_art_ver = 1;
static uint32_t s_title_ver = 1;
static uint32_t s_track_start_ms = 0;

static uint16_t s_cover_buf[2][LIVE_COVER_W * LIVE_COVER_H];
static uint8_t s_title_buf[2][AUDIO_NP_BMP_W * AUDIO_NP_BMP_H];
static lv_image_dsc_t s_cover_dsc[2];
static lv_image_dsc_t s_title_dsc[2];
static bool s_slot_has_cover[2];
static bool s_slot_has_title[2];
static uint8_t s_img_front = 0;

static uint32_t s_img_req_gen = 0;
static uint32_t s_img_applied_gen = 0;
static uint32_t s_img_ready_ms = 0;
static uint32_t s_last_art_ver = 0;
static uint32_t s_last_title_ver = 0;
static bool s_last_has_art = false;
static bool s_last_has_title = false;

static void render_cover_rgb565(uint16_t *dst, uint8_t theme)
{
    for (int y = 0; y < (int)LIVE_COVER_H; y++) {
        for (int x = 0; x < (int)LIVE_COVER_W; x++) {
            int dx = x - 72;
            int dy = y - 72;
            int d2 = dx * dx + dy * dy;
            uint8_t r, g, b;
            if (theme == 0) {
                // Warm Leica Red & Charcoal Vinyl Cover
                if (d2 < 18 * 18) { r = 245; g = 245; b = 243; }
                else if (d2 < 46 * 46) { r = 229; g = 37; b = 33; }
                else if (y > 112) { r = 24; g = 24; b = 28; }
                else { r = (uint8_t)(28 + y / 2); g = (uint8_t)(16 + x / 6); b = 22; }
            } else {
                // Cool Braun Cobalt & Silver Geometric Cover
                if (d2 > 34 * 34 && d2 < 48 * 48) { r = 56; g = 189; b = 248; }
                else if (x > 20 && x < 42 && y > 20 && y < 124) { r = 245; g = 245; b = 243; }
                else { r = 16; g = (uint8_t)(28 + y / 3); b = (uint8_t)(52 + x / 2); }
            }
            dst[y * LIVE_COVER_W + x] = rgb565(r, g, b);
        }
    }
}

static void render_title_a8(uint8_t *dst, const sim_track_t *tr)
{
    memset(dst, 0, AUDIO_NP_BMP_W * AUDIO_NP_BMP_H);
    draw_text_a8(dst, AUDIO_NP_BMP_W, AUDIO_NP_BMP_H, 0, 6, 3, 255, tr->title);
    draw_text_a8(dst, AUDIO_NP_BMP_W, AUDIO_NP_BMP_H, 0, 42, 2, 175, tr->artist);
}

static void bump_track_versions(void)
{
    s_media_ver++;
    s_art_ver++;
    s_title_ver++;
    s_track_start_ms = lv_tick_get();
}

void live_devices_audio_next_track(void)
{
    s_track_idx = (uint8_t)((s_track_idx + 1U) % 3U);
    s_assets_cleared = false;
    bump_track_versions();
}

void live_devices_audio_prev_track(void)
{
    s_track_idx = (uint8_t)((s_track_idx + 2U) % 3U);
    s_assets_cleared = false;
    bump_track_versions();
}

void live_devices_audio_clear_assets(void)
{
    s_assets_cleared = true;
    s_art_ver++;
    s_title_ver++;
}

void audio_store_get_snapshot(audio_snapshot_t *a)
{
    if (a == NULL) return;
    const sim_track_t *tr = &s_tracks[s_track_idx];
    const bool has_art = !s_assets_cleared && tr->has_cover;
    const bool has_np = !s_assets_cleared && tr->has_title_bmp;
    const uint32_t elapsed = (lv_tick_get() - s_track_start_ms) / 1000U;

    memset(a, 0, sizeof(*a));
    a->live = true;
    a->playing = s_playing;
    a->muted = s_muted;
    a->volume_pct = s_volume;
    a->dur_sec = tr->dur_sec;
    a->pos_sec = s_playing ? (elapsed % tr->dur_sec) : (elapsed % tr->dur_sec);
    strncpy(a->title, tr->title, sizeof(a->title) - 1);
    strncpy(a->artist, tr->artist, sizeof(a->artist) - 1);
    strncpy(a->source, tr->source, sizeof(a->source) - 1);
    a->media_version = s_media_ver;
    a->has_art = has_art;
    a->art_version = s_art_ver;
    a->has_np_bmp = has_np;
    a->np_bmp_version = s_title_ver;

    const unsigned phase = lv_tick_get() / 80U;
    a->vu_l = s_playing && !s_muted ? (0.45f + 0.35f * sinf((float)phase * 0.23f)) : 0.0f;
    a->vu_r = s_playing && !s_muted ? (0.42f + 0.32f * cosf((float)phase * 0.19f)) : 0.0f;
    a->peak_l = a->vu_l;
    a->peak_r = a->vu_r;
    for (int i = 0; i < AUDIO_BAND_COUNT; ++i) {
        const float v = (s_playing && !s_muted) ? (float)((i * 7U + phase) % 24U) / 25.0f : 0.0f;
        a->bands[i] = v;
        a->peaks[i] = v;
    }
}

void audio_store_toggle_local_play(void)
{
    s_playing = !s_playing;
    s_media_ver++;
}

void audio_store_toggle_local_mute(void)
{
    s_muted = !s_muted;
}

void audio_store_set_local_volume(uint8_t pct)
{
    s_volume = pct > 100 ? 100 : pct;
}

bool audio_store_copy_art_jpeg(uint8_t *a, size_t b, size_t *c, uint32_t *d)
{
    (void)a; (void)b; (void)c; (void)d;
    return false;
}

bool audio_store_build_np_bmp_a8(uint8_t *a, size_t b, lv_image_dsc_t *c, uint32_t *d)
{
    (void)a; (void)b; (void)c; (void)d;
    return false;
}

void audio_images_poll(const audio_snapshot_t *snap, const lv_image_dsc_t **cover,
                       const lv_image_dsc_t **title)
{
    *cover = NULL;
    *title = NULL;
    if (snap == NULL) return;

    if (s_last_art_ver != snap->art_version || s_last_title_ver != snap->np_bmp_version ||
        s_last_has_art != snap->has_art || s_last_has_title != snap->has_np_bmp) {
        s_last_art_ver = snap->art_version;
        s_last_title_ver = snap->np_bmp_version;
        s_last_has_art = snap->has_art;
        s_last_has_title = snap->has_np_bmp;
        s_img_req_gen++;
        s_img_ready_ms = lv_tick_get() + 20U;
    }

    if (s_img_applied_gen != s_img_req_gen) {
        if (lv_tick_get() < s_img_ready_ms) {
            // Keep serving previous front buffer while back buffer prepares
            if (s_slot_has_cover[s_img_front]) *cover = &s_cover_dsc[s_img_front];
            if (s_slot_has_title[s_img_front]) *title = &s_title_dsc[s_img_front];
            return;
        }
        const uint8_t back = (uint8_t)(s_img_front ^ 1U);
        const sim_track_t *tr = &s_tracks[s_track_idx];
        s_slot_has_cover[back] = snap->has_art;
        s_slot_has_title[back] = snap->has_np_bmp;

        if (snap->has_art) {
            render_cover_rgb565(s_cover_buf[back], tr->cover_theme);
            memset(&s_cover_dsc[back], 0, sizeof(s_cover_dsc[back]));
            s_cover_dsc[back].header.magic = LV_IMAGE_HEADER_MAGIC;
            s_cover_dsc[back].header.cf = LV_COLOR_FORMAT_RGB565;
            s_cover_dsc[back].header.w = LIVE_COVER_W;
            s_cover_dsc[back].header.h = LIVE_COVER_H;
            s_cover_dsc[back].header.stride = LIVE_COVER_W * 2U;
            s_cover_dsc[back].data_size = (uint32_t)(LIVE_COVER_W * LIVE_COVER_H * 2U);
            s_cover_dsc[back].data = (const uint8_t *)s_cover_buf[back];
        }
        if (snap->has_np_bmp) {
            render_title_a8(s_title_buf[back], tr);
            memset(&s_title_dsc[back], 0, sizeof(s_title_dsc[back]));
            s_title_dsc[back].header.magic = LV_IMAGE_HEADER_MAGIC;
            s_title_dsc[back].header.cf = LV_COLOR_FORMAT_A8;
            s_title_dsc[back].header.w = AUDIO_NP_BMP_W;
            s_title_dsc[back].header.h = AUDIO_NP_BMP_H;
            s_title_dsc[back].header.stride = AUDIO_NP_BMP_W;
            s_title_dsc[back].data_size = (uint32_t)(AUDIO_NP_BMP_W * AUDIO_NP_BMP_H);
            s_title_dsc[back].data = s_title_buf[back];
        }
        s_img_front = back;
        s_img_applied_gen = s_img_req_gen;
    }

    if (s_slot_has_cover[s_img_front]) *cover = &s_cover_dsc[s_img_front];
    if (s_slot_has_title[s_img_front]) *title = &s_title_dsc[s_img_front];
}

void live_devices_init(void)
{
    live_devices_gallery_restore();
    s_playing = true;
    s_muted = false;
    s_volume = 58;
    s_track_idx = 0;
    s_assets_cleared = false;
    s_media_ver = 1;
    s_art_ver = 1;
    s_title_ver = 1;
    s_track_start_ms = lv_tick_get();
}
