// Keep the original NVS keys for bidirectional firmware upgrades.
#include "preferences.h"
#include "telemetry_model.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "nvs.h"

static QueueHandle_t updates;
static const char *TAG = "preferences";

static uint8_t read_byte(nvs_handle_t h, const char *key, uint8_t lo, uint8_t hi, uint8_t fallback)
{
    uint8_t val;
    return nvs_get_u8(h, key, &val) == ESP_OK && val >= lo && val <= hi ? val : fallback;
}

static esp_err_t save(const device_preferences_t *p)
{
    nvs_handle_t h;
    esp_err_t err = nvs_open("subscreen", NVS_READWRITE, &h);
    if (err != ESP_OK) return err;
    err = nvs_set_u32(h, "accent", p->accent);
    if (err == ESP_OK) err = nvs_set_u8(h, "cpu_alrt", p->cpu_alert);
    if (err == ESP_OK) err = nvs_set_u8(h, "gpu_alrt", p->gpu_alert);
    if (err == ESP_OK) err = nvs_set_u8(h, "face_idx", p->face);
    if (err == ESP_OK) err = nvs_set_u8(h, "mode_idx", p->mode);
    if (err == ESP_OK) err = nvs_set_u8(h, "light_th", p->light);
    if (err == ESP_OK) err = nvs_set_u8(h, "rot180", p->rotated);
    if (err == ESP_OK) err = nvs_set_u8(h, "gal_slot", p->gal_slot);
    if (err == ESP_OK && p->brightness >= 5) err = nvs_set_u8(h, "bl_pct", p->brightness);
    if (err == ESP_OK) err = nvs_commit(h);
    nvs_close(h);
    return err;
}

static void writer(void *unused)
{
    (void)unused;
    device_preferences_t prefs;
    for (;;) {
        xQueueReceive(updates, &prefs, portMAX_DELAY);
        for (;;) {
            // Coalesce slider drags. Every queued item is a complete durable snapshot.
            if (xQueueReceive(updates, &prefs, pdMS_TO_TICKS(1500)) == pdTRUE) continue;
            esp_err_t err = save(&prefs);
            if (err == ESP_OK) break;
            ESP_LOGW(TAG, "NVS commit failed: %s", esp_err_to_name(err));
            vTaskDelay(pdMS_TO_TICKS(5000));
        }
    }
}

device_preferences_t preferences_init(void)
{
    device_preferences_t p = {.brightness = 45, .accent = TELEMETRY_DEFAULT_ACCENT,
        .cpu_alert = TELEMETRY_DEFAULT_ALERT, .gpu_alert = TELEMETRY_DEFAULT_ALERT,
        .gal_slot = 254U};
    nvs_handle_t h;
    if (nvs_open("subscreen", NVS_READONLY, &h) == ESP_OK) {
        p.mode = read_byte(h, "mode_idx", 0, 4, 0);
        p.face = read_byte(h, "face_idx", 0, 3, 0);
        p.light = read_byte(h, "light_th", 0, 1, 0);
        p.rotated = read_byte(h, "rot180", 0, 1, 0);
        p.brightness = read_byte(h, "bl_pct", 5, 100, p.brightness);
        p.cpu_alert = read_byte(h, "cpu_alrt", 60, 100, p.cpu_alert);
        p.gpu_alert = read_byte(h, "gpu_alrt", 60, 100, p.gpu_alert);
        uint8_t gs = 254U;
        if (nvs_get_u8(h, "gal_slot", &gs) == ESP_OK && (gs < 10U || gs >= 254U)) {
            p.gal_slot = gs;
        }
        uint32_t rgb;
        if (nvs_get_u32(h, "accent", &rgb) == ESP_OK) p.accent = rgb & 0xffffffU;
        nvs_close(h);
    }
    updates = xQueueCreate(1, sizeof(p));
    if (!updates || xTaskCreate(writer, "preferences", 4096, NULL, 2, NULL) != pdPASS) {
        if (updates) vQueueDelete(updates);
        updates = NULL;
        ESP_LOGE(TAG, "Preferences are read-only");
    }
    return p;
}

void preferences_submit(const device_preferences_t *prefs)
{
    if (updates) xQueueOverwrite(updates, prefs);
}
