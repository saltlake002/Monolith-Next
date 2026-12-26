// Single-threaded virt machine. UART carries input + framed events/prefs, QMP reads RGB frame.
#include "bsp_display.h"
#include "live_devices.h"
#include "ui/ui_manager.h"
#include "ui/ui_theme.h"
#include "core/telemetry_store.h"
#include "core/ai_store.h"
#include "core/ai_ack.h"
#include "core/audio_store.h"
#include "core/gallery_store.h"
#include "comm/usb_link.h"
#include <math.h>
#include <stdio.h>
#include <string.h>

static uint8_t canvas[UI_SCREEN_W * UI_SCREEN_H * 3];
static telemetry_snapshot_t tel;
static ai_snapshot_t ai = {
    .has_live = true,
    .version = 1,
    .active_cnt = 1,
    .beacon_state = AI_STATE_WORKING,
    .codex_state = AI_STATE_WORKING,
    .usage_mask = 7
};
static const uint8_t *left, *right;
static int split, top, bottom, origin;
static bool s_frame_dirty = true;
static int s_last_step = -1;
static lv_indev_data_t pointer;
static volatile uint8_t *const uart = (void *)0x10000000;
bool sleeping;
lv_timer_t *ui_timer_sim;

// ============================================================================
// Framed guest->host event & preference outbox (flushed strictly before marker)
// Wire record format: [tag: u8 ('E' or 'P')][len: u16 LE][payload: len bytes]
// Frame boundary: '!' when frame pixels changed, '.' when frame is unchanged.
// ============================================================================

#define SIM_OUTBOX_CAP 1024U
static uint8_t s_outbox[SIM_OUTBOX_CAP];
static size_t s_outbox_len = 0;

static void uart_put(uint8_t b)
{
    uart[0] = b;
}

static void queue_record(uint8_t tag, const void *payload, size_t len)
{
    if (len > 255 || s_outbox_len + 3 + len > SIM_OUTBOX_CAP) return;
    s_outbox[s_outbox_len++] = tag;
    s_outbox[s_outbox_len++] = (uint8_t)(len & 0xFFU);
    s_outbox[s_outbox_len++] = (uint8_t)((len >> 8) & 0xFFU);
    if (len > 0) {
        memcpy(s_outbox + s_outbox_len, payload, len);
        s_outbox_len += len;
    }
}

static void flush_frame_records(bool pixel_dirty)
{
    for (size_t i = 0; i < s_outbox_len; i++) {
        uart_put(s_outbox[i]);
    }
    s_outbox_len = 0;
    uart_put(pixel_dirty ? '!' : '.');
}

void usb_link_send(const char *msg, size_t n)
{
    if (msg == NULL || n == 0) return;
    while (n > 0 && (msg[n - 1] == '\n' || msg[n - 1] == '\r')) n--;
    if (n > 0) queue_record('E', msg, n);
}

bool usb_link_emit_applied(uint32_t seq, uint8_t preferred, uint8_t mode, uint8_t face, bool dim)
{
    char buf[72];
    const int n = snprintf(buf, sizeof(buf), "APPLIED seq=%lu pref=%u mode=%u face=%u dim=%u",
                           (unsigned long)seq, (unsigned)preferred, (unsigned)mode,
                           (unsigned)face, dim ? 1U : 0U);
    if (n > 0 && n < (int)sizeof(buf)) queue_record('E', buf, (size_t)n);
    return true;
}

bool usb_link_emit_state(uint8_t face, uint8_t brightness, bool light, bool rot180, uint8_t mode)
{
    char buf[72];
    const int n = snprintf(buf, sizeof(buf), "STATE mode=%u face=%u bl=%u light=%u rot=%u",
                           (unsigned)mode, (unsigned)face, (unsigned)brightness,
                           light ? 1U : 0U, rot180 ? 1U : 0U);
    if (n > 0 && n < (int)sizeof(buf)) queue_record('E', buf, (size_t)n);
    return true;
}

void usb_link_emit_action(const char *action_cmd)
{
    if (action_cmd == NULL || action_cmd[0] == '\0') return;
    if (strcmp(action_cmd, "MEDIA_NEXT") == 0) {
        live_devices_audio_next_track();
    } else if (strcmp(action_cmd, "MEDIA_PREV") == 0) {
        live_devices_audio_prev_track();
    }
    char buf[80];
    const int n = snprintf(buf, sizeof(buf), "ACT %s", action_cmd);
    if (n > 0 && n < (int)sizeof(buf)) queue_record('E', buf, (size_t)n);
}

void preferences_submit(const device_preferences_t *prefs)
{
    if (prefs == NULL) return;
    uint8_t pkt[12];
    pkt[0] = prefs->mode;
    pkt[1] = prefs->face;
    pkt[2] = prefs->brightness;
    pkt[3] = prefs->rotated ? 1U : 0U;
    pkt[4] = prefs->light ? 1U : 0U;
    pkt[5] = prefs->cpu_alert;
    pkt[6] = prefs->gpu_alert;
    pkt[7] = 0U;
    memcpy(pkt + 8, &prefs->accent, 4);
    queue_record('P', pkt, sizeof(pkt));
}

// ============================================================================
// Simulated telemetry / AI / software display compositor
// ============================================================================

static void sample(telemetry_snapshot_t *s)
{
    *s = (telemetry_snapshot_t){
        .cpu_short = "9850X3D", .gpu_short = "RX 7800 XT",
        .cpu_full = "RYZEN 7 9850X3D", .gpu_full = "RADEON RX 7800 XT",
        .accent_rgb = 0xe52521, .cpu_alert_c = 82, .gpu_alert_c = 82,
        .config_version = 1, .hist_version = 1, .mode = TELEMETRY_MODE_LIVE,
        .smooth = {
            .valid = TEL_ALL, .cpu_usage = 44, .cpu_temp = 58, .cpu_clock_mhz = 5180,
            .cpu_power_w = 64, .gpu_usage = 80, .gpu_temp = 66, .gpu_clock_mhz = 2610,
            .gpu_power_w = 215, .vram_used_gb = 10.6f, .vram_total_gb = 16,
            .ram_used_gb = 16.4f, .ram_total_gb = 32, .fps = 148, .fps_1p_low = 118
        }
    };
    for (int i = 0; i < TELEMETRY_HISTORY_LEN; ++i) {
        s->hist_cpu_usage[i] = (i * 7) % 101;
        s->hist_gpu_usage[i] = (i * 13) % 101;
    }
}

void telemetry_store_get_snapshot(telemetry_snapshot_t *out) { *out = tel; }
void telemetry_store_set_theme(uint32_t c, uint8_t cpu, uint8_t gpu)
{
    tel.accent_rgb = c;
    tel.cpu_alert_c = cpu;
    tel.gpu_alert_c = gpu;
    tel.config_version++;
}
void telemetry_store_tick(float dt)
{
    (void)dt;
    static uint32_t last;
    if (lv_tick_get() - last < 350) return;
    last = lv_tick_get();
    tel.smooth.cpu_usage = 49 + 29 * sinf(last * 0.001f);
    tel.smooth.gpu_usage = 61 + 32 * cosf(last * 0.0008f);
    tel.hist_version++;
    ai.version++;
}
void audio_store_tick(float dt, bool demo) { (void)dt; (void)demo; }
void ai_store_ack_local(void)
{
    ai_ack_snapshot(&ai);
}
void ai_store_get_snapshot(ai_snapshot_t *out) { *out = ai; }
void ai_store_expire(int64_t t) { (void)t; }
bool ai_store_has_attention(void) { return false; }

#define STRIDE (UI_SCREEN_W * 3)
int bsp_display_capture_lv_region(uint8_t *dst, size_t cap, int y, int h)
{
    if (cap < (size_t)(h * STRIDE)) return -1;
    memcpy(dst, canvas + y * STRIDE, (size_t)(h * STRIDE));
    return 0;
}
void bsp_display_clear_swipe_frame(void)
{
    if (left || right) s_frame_dirty = true;
    left = right = NULL;
}
int bsp_display_finish_swipe_seamless(const uint8_t *p, size_t n, int y, int h, int skip)
{
    bsp_display_clear_swipe_frame();
    if (!p || n < (size_t)(h * STRIDE)) return -1;
    memcpy(canvas + (y + skip) * STRIDE, p + skip * STRIDE, (size_t)((h - skip) * STRIDE));
    s_frame_dirty = true;
    return 0;
}
void bsp_display_set_swipe_frame(const uint8_t *a, const uint8_t *b, int x, int y, int h, int skip)
{
    const int clamped = LV_CLAMP(0, x, UI_SCREEN_W);
    if (left != a || right != b || split != clamped || origin != y || top != y + skip || bottom != y + h) {
        s_frame_dirty = true;
    }
    left = a;
    right = b;
    split = clamped;
    origin = y;
    top = y + skip;
    bottom = y + h;
}
static void export_rgb(int step)
{
    uint8_t *out = (void *)0x83000000;
    for (int y = 0; y < UI_SCREEN_H; y += step) {
        for (int x = 0; x < UI_SCREEN_W; x += step) {
            const uint8_t *p = canvas + y * STRIDE + x * 3;
            if (left && y >= top && y < bottom) {
                int sx = x + split;
                const uint8_t *img = sx < UI_SCREEN_W ? left : right;
                if (img) p = img + (y - origin) * STRIDE + (sx % UI_SCREEN_W) * 3;
            }
            *out++ = p[2];
            *out++ = p[1];
            *out++ = p[0];
        }
    }
}
static void read_pointer(lv_indev_t *in, lv_indev_data_t *out)
{
    (void)in;
    out->point = pointer.point;
    out->state = pointer.state;
}
static void flush(lv_display_t *d, const lv_area_t *a, uint8_t *p)
{
    (void)a; (void)p;
    s_frame_dirty = true;
    lv_display_flush_ready(d);
}
static uint8_t byte(void)
{
    while (!(uart[5] & 1)) {}
    return uart[0];
}

int main(void)
{
    lv_init();
    sample(&tel);
    live_devices_init();
    ai.quotas[0].rem_pct = 73;
    ai.periods[0].total_k = 14200;

    lv_display_t *d = lv_display_create(UI_SCREEN_W, UI_SCREEN_H);
    lv_display_set_color_format(d, LV_COLOR_FORMAT_RGB888);
    lv_display_set_buffers(d, canvas, NULL, sizeof(canvas), LV_DISPLAY_RENDER_MODE_DIRECT);
    lv_display_set_flush_cb(d, flush);
    lv_indev_t *in = lv_indev_create();
    lv_indev_set_type(in, LV_INDEV_TYPE_POINTER);
    lv_indev_set_mode(in, LV_INDEV_MODE_EVENT);
    lv_indev_set_read_cb(in, read_pointer);
    // Match the panel gesture threshold and inertia in bsp_touch.
    lv_indev_set_scroll_limit(in, 4);
    lv_indev_set_scroll_throw(in, 10);

    // Handshake initial persisted preferences from simulator host
    uart_put('?');
    uint8_t init_pkt[12];
    for (size_t i = 0; i < sizeof(init_pkt); i++) init_pkt[i] = byte();
    uint32_t accent = 0xe52521;
    memcpy(&accent, init_pkt + 8, 4);
    device_preferences_t prefs = {
        .mode = init_pkt[0] < 5 ? init_pkt[0] : 0,
        .face = init_pkt[1] < 4 ? init_pkt[1] : 0,
        .brightness = init_pkt[2] >= 15 && init_pkt[2] <= 100 ? init_pkt[2] : 90,
        .rotated = init_pkt[3] != 0,
        .light = init_pkt[4] != 0,
        .cpu_alert = init_pkt[5] >= 60 && init_pkt[5] <= 100 ? init_pkt[5] : 82,
        .gpu_alert = init_pkt[6] >= 60 && init_pkt[6] <= 100 ? init_pkt[6] : 82,
        .gal_slot = GALLERY_CLOCK_SLOT,
        .accent = accent & 0x00FFFFFFU,
    };
    telemetry_store_set_theme(prefs.accent, prefs.cpu_alert, prefs.gpu_alert);

    if (ui_manager_init(d, &prefs) != ESP_OK) return 1;
    flush_frame_records(false);

    for (;;) {
        uint8_t cmd = byte(), dt = byte(), step = byte(), pressed = byte();
        int x = byte(); x += byte() << 8;
        int y = byte(); y += byte() << 8;
        if (!step) step = 1;
        if (step != s_last_step) {
            s_last_step = step;
            s_frame_dirty = true;
        }
        lv_tick_inc(dt);
        ui_manager_notify_live_rx();
        if (cmd >= 1 && cmd <= 5) ui_manager_request_mode(cmd - 1);
        else if (cmd >= 6 && cmd <= 9) ui_manager_request_face(cmd - 6);
        else if (cmd == 10 || cmd == 11) ui_manager_request_light_theme(cmd == 11);
        else if (cmd == 12) live_devices_audio_next_track();
        else if (cmd == 13) live_devices_audio_clear_assets();
        else if (cmd == 14) live_devices_gallery_clear();
        else if (cmd == 15) live_devices_gallery_restore();

        pointer.point = (lv_point_t){x, y};
        pointer.state = pressed ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED;
        lv_indev_read(in);
        lv_timer_handler();
        lv_refr_now(d);
        const bool dirty = s_frame_dirty;
        if (dirty) {
            export_rgb(step);
            s_frame_dirty = false;
        }
        flush_frame_records(dirty);
    }
}
