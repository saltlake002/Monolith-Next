// -*- coding: utf-8 -*-
#include "usb_link.h"
#include "wire.h"
#include "bsp_display.h"
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include "esp_heap_caps.h"
#include "protocol.h"
#include "usb_ota.h"
#include "core/gallery_store.h"

#include "esp_check.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "freertos/semphr.h"
#include "freertos/queue.h"
#include "tinyusb.h"
#include "tinyusb_default_config.h"
#include "tinyusb_cdc_acm.h"
#include "tusb.h"

static const char *TAG = "usb_link";
static uint8_t s_rx_buf[1024];
static TaskHandle_t s_rx_task, s_preview_task;
static TaskHandle_t s_writer;
static QueueHandle_t s_replies, s_previews;
static StaticSemaphore_t s_reply_lock_buf, s_reply_done_buf;
static SemaphoreHandle_t s_reply_lock, s_reply_done;
static uint16_t *s_preview_buf;
static atomic_bool s_preview_busy;
static atomic_uint s_tx_failures, s_dropped_actions;
static atomic_bool s_ready;
static atomic_uint s_request, s_generation;
static uint8_t s_packet[20 + WIRE_MAX], s_encoded[2 + 2 * sizeof(s_packet)];

static void cdc_rx_callback(int itf, cdcacm_event_t *event)
{
    (void)event;
    (void)itf;
    // TinyUSB runs this callback in task context. Leave data in its FIFO for
    // the sole reader so backpressure is handled by the USB endpoint.
    xTaskNotifyGive(s_rx_task);
}

static void drain_rx(void)
{
    const tinyusb_cdcacm_itf_t itf = TINYUSB_CDC_ACM_0;
    size_t rx_size = 0;
    while (tinyusb_cdcacm_read((tinyusb_cdcacm_itf_t)itf, s_rx_buf, sizeof(s_rx_buf), &rx_size) == ESP_OK &&
           rx_size > 0) {
        protocol_feed_bytes(s_rx_buf, rx_size);
    }
}

static void receive_task(void *unused)
{
    (void)unused;
    for (;;) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        drain_rx();
    }
}

void usb_link_reset_session(void)
{
    atomic_store(&s_request, 0);
    atomic_fetch_add(&s_generation, 1);
}

// Only the TX worker accesses TinyUSB output and the two packet buffers.
static bool write_bytes(const uint8_t *data, size_t len)
{
    TickType_t start = xTaskGetTickCount();
    while (len) {
        size_t written = tinyusb_cdcacm_write_queue(TINYUSB_CDC_ACM_0, data, len);
        tinyusb_cdcacm_write_flush(TINYUSB_CDC_ACM_0, 0);
        if (written > len) return false;
        len -= written;
        data += written;
        if (len && xTaskGetTickCount() - start > pdMS_TO_TICKS(80)) return false;
        if (!written) vTaskDelay(1);
    }
    return true;
}

static bool send_packet(uint8_t ch, uint16_t kind, uint32_t seq, uint32_t len)
{
    s_packet[0] = 'M';
    s_packet[1] = 'O';
    s_packet[2] = WIRE_VERSION;
    s_packet[3] = ch;
    memcpy(s_packet + 4, &kind, 2);
    s_packet[6] = 0;
    s_packet[7] = 0;
    memcpy(s_packet + 8, &seq, 4);
    memcpy(s_packet + 12, &len, 4);
    uint32_t crc = wire_crc(s_packet, 16 + len);
    memcpy(s_packet + 16 + len, &crc, 4);
    size_t pos = 0;
    s_encoded[pos++] = 254;
    for (size_t i = 0; i < 20 + len; i++) {
        uint8_t b = s_packet[i];
        if (b >= 253) {
            s_encoded[pos++] = 253;
            b ^= 32;
        }
        s_encoded[pos++] = b;
    }
    s_encoded[pos++] = 255;
    return write_bytes(s_encoded, pos);
}

static bool x5_put_u32(size_t *pos, uint32_t value)
{
    if (*pos + 5 > WIRE_MAX) return false;
    s_packet[16 + (*pos)++] = 255;
    memcpy(s_packet + 16 + *pos, &value, 4);
    *pos += 4;
    return true;
}

static bool x5_put_str(size_t *pos, const char *s, size_t len)
{
    if (len >= 255 || *pos + 1 + len > WIRE_MAX) return false;
    s_packet[16 + (*pos)++] = (uint8_t)len;
    if (len > 0) {
        memcpy(s_packet + 16 + *pos, s, len);
        *pos += len;
    }
    return true;
}

// Protocol workers lend their payload until completion (notably the final OTA ACK).
// Serialized via static s_reply_lock + s_reply_done so no stack addresses enter queues.
typedef struct {
    uint8_t channel;
    uint16_t kind;
    const char *name;
    uint32_t numbers[2];
    unsigned count;
    const char *text;
    const char *const *fields;
    size_t length;
    bool reboot;
} reply_t;

typedef struct {
    uint32_t seq, offset;
    uint16_t *pixels;
} preview_t;

static void reply(reply_t msg)
{
    if (!atomic_load(&s_ready)) return;
    xSemaphoreTake(s_reply_lock, portMAX_DELAY);
    (void)xSemaphoreTake(s_reply_done, 0);
    if (xQueueSend(s_replies, &msg, pdMS_TO_TICKS(120)) != pdTRUE) {
        atomic_fetch_add(&s_tx_failures, 1);
        xSemaphoreGive(s_reply_lock);
        return;
    }
    xTaskNotifyGive(s_writer);
    // A queued reply borrows caller memory. Never return before TX signals completion.
    xSemaphoreTake(s_reply_done, portMAX_DELAY);
    xSemaphoreGive(s_reply_lock);
}

void usb_link_send(const char *data, size_t len)
{
    if (data && len) reply((reply_t){.text = data, .length = len});
}

typedef enum { UI_ACTION, UI_APPLIED, UI_STATE } ui_event_kind_t;
typedef struct {
    ui_event_kind_t kind;
    uint32_t generation;
    TickType_t created;
    union {
        char action[64];
        uint32_t fields[5];
    };
} ui_event_t;

static QueueHandle_t s_events, s_latest_state;

static bool enqueue_ui(ui_event_t *event)
{
    if (!atomic_load(&s_ready)) return false;
    event->generation = atomic_load(&s_generation);
    event->created = xTaskGetTickCount();
    BaseType_t ok = event->kind == UI_STATE
        ? xQueueOverwrite(s_latest_state, event) : xQueueSend(s_events, event, 0);
    if (ok != pdPASS) return false;
    xTaskNotifyGive(s_writer);
    return true;
}

bool usb_link_emit_applied(uint32_t seq, uint8_t preferred, uint8_t mode, uint8_t face, bool dim)
{
    ui_event_t event = {.kind = UI_APPLIED, .fields = {seq, preferred, mode, face, dim}};
    return enqueue_ui(&event);
}

bool usb_link_emit_state(uint8_t face, uint8_t brightness, bool light, bool rot180, uint8_t mode)
{
    ui_event_t event = {.kind = UI_STATE, .fields = {face, brightness, light, rot180, mode}};
    return enqueue_ui(&event);
}

void usb_link_emit_action(const char *action_cmd)
{
    if (!action_cmd || !*action_cmd) return;
    ui_event_t event = {.kind = UI_ACTION};
    if (strlcpy(event.action, action_cmd, sizeof(event.action)) >= sizeof(event.action) ||
        !enqueue_ui(&event)) atomic_fetch_add(&s_dropped_actions, 1);
}

static bool write_ui_frame(const ui_event_t *e)
{
    const bool state = e->kind == UI_STATE;
    size_t pos = 0;
    if (e->kind == UI_ACTION) {
        const char *comma = strchr(e->action, ',');
        size_t len = comma ? (size_t)(comma - e->action) : strlen(e->action);
        if (!x5_put_str(&pos, e->action, len)) return false;
        if (comma && !x5_put_str(&pos, comma + 1, strlen(comma + 1))) return false;
        return send_packet(WIRE_EVT_ACT_CHANNEL, WIRE_EVT_ACT, 0, (uint32_t)pos);
    }
    for (unsigned i = 0; i < 5; ++i) {
        if (!x5_put_u32(&pos, e->fields[i])) return false;
    }
    return send_packet(state ? WIRE_EVT_STATE_CHANNEL : WIRE_EVT_APPLIED_CHANNEL,
                       state ? WIRE_EVT_STATE : WIRE_EVT_APPLIED, 0, (uint32_t)pos);
}

#define REPLY(name_) .channel = WIRE_EVT_##name_##_CHANNEL, .kind = WIRE_EVT_##name_, .name = #name_

void usb_link_emit_asset_ok(uint32_t seq)
{
    reply((reply_t){REPLY(ASSET_OK), .numbers = {seq}, .count = 1});
}

void usb_link_emit_gal_list(uint16_t mask, bool clip)
{
    reply((reply_t){REPLY(GAL_LIST), .numbers = {mask, clip}, .count = 2});
}

void usb_link_emit_gal_ready(uint32_t chunk_size, uint8_t slot)
{
    reply((reply_t){REPLY(GAL_READY), .numbers = {chunk_size, slot}, .count = 2});
}

void usb_link_emit_gal_ack(uint32_t offset)
{
    reply((reply_t){REPLY(GAL_ACK), .numbers = {offset}, .count = 1});
}

void usb_link_emit_gal_ok(uint8_t slot, uint8_t count)
{
    reply((reply_t){REPLY(GAL_OK), .numbers = {slot, count}, .count = 2});
}

void usb_link_emit_gal_simple(uint16_t kind)
{
    if (kind == WIRE_EVT_GAL_CLEARED) reply((reply_t){REPLY(GAL_CLEARED)});
    if (kind == WIRE_EVT_GAL_DELETED) reply((reply_t){REPLY(GAL_DELETED)});
}

void usb_link_emit_gal_err(const char *reason)
{
    if (reason) reply((reply_t){REPLY(GAL_ERR), .text = reason});
}

void usb_link_emit_ota_ready(uint32_t chunk_size, const char *slot_label)
{
    if (slot_label) reply((reply_t){REPLY(OTA_READY), .numbers = {chunk_size}, .count = 1, .text = slot_label});
}

void usb_link_emit_ota_ack(uint32_t offset)
{
    reply((reply_t){REPLY(OTA_ACK), .numbers = {offset}, .count = 1});
}

void usb_link_emit_ota_ok(const char *slot_label)
{
    if (slot_label) reply((reply_t){REPLY(OTA_OK), .text = slot_label});
}

void usb_link_emit_ota_err(const char *reason)
{
    if (reason) reply((reply_t){REPLY(OTA_ERR), .text = reason});
}

void usb_link_emit_perf(const char *const *fields, size_t count)
{
    if (fields) reply((reply_t){REPLY(PERF), .fields = fields, .length = count});
}

#undef REPLY

static bool write_reply(const reply_t *r)
{
    if (r->reboot) {
        (void)tinyusb_cdcacm_write_flush(TINYUSB_CDC_ACM_0, pdMS_TO_TICKS(150));
        vTaskDelay(pdMS_TO_TICKS(60));
        return tud_disconnect();
    }
    if (!r->name) return write_bytes((const uint8_t *)r->text, r->length);
    size_t pos = 0;
    for (unsigned i = 0; i < r->count; ++i)
        if (!x5_put_u32(&pos, r->numbers[i])) return false;
    if (r->text && !x5_put_str(&pos, r->text, strlen(r->text))) return false;
    for (size_t i = 0; i < r->length; ++i)
        if (!x5_put_str(&pos, r->fields[i], strlen(r->fields[i]))) return false;
    return send_packet(r->channel, r->kind, 0, (uint32_t)pos);
}

static bool preview_chunk(preview_t *p)
{
    if (p->seq != atomic_load(&s_request) || usb_ota_is_active() || gallery_upload_is_active()) return false;
    const size_t bytes = BSP_PREVIEW_PIXELS * sizeof(uint16_t);
    size_t n = bytes - p->offset < 1024 ? bytes - p->offset : 1024;
    memcpy(s_packet + 16, &p->offset, 4);
    memcpy(s_packet + 20, (uint8_t *)p->pixels + p->offset, n);
    if (!send_packet(WIRE_PREVIEW_ROWS_CHANNEL, WIRE_PREVIEW_ROWS, p->seq, n + 4)) {
        atomic_fetch_add(&s_tx_failures, 1);
        return false;
    }
    p->offset += n;
    return p->offset < bytes;
}

static void tx_task(void *unused)
{
    (void)unused;
    preview_t preview = {0};
    for (;;) {
        reply_t r;
        if (xQueueReceive(s_replies, &r, 0)) {
            if (!write_reply(&r)) atomic_fetch_add(&s_tx_failures, 1);
            xSemaphoreGive(s_reply_done);
            continue;
        }
        ui_event_t e;
        if (xQueueReceive(s_events, &e, 0) || xQueueReceive(s_latest_state, &e, 0)) {
            if (e.generation != atomic_load(&s_generation)) continue;
            if (!tud_mounted()) {
                // Offline touch changes are persisted locally, never replay them on another host.
                atomic_fetch_add(&s_dropped_actions, 1);
                continue;
            }
            if (e.kind != UI_STATE && xTaskGetTickCount() - e.created >= pdMS_TO_TICKS(1500)) {
                atomic_fetch_add(&s_dropped_actions, 1);
                continue;
            }
            if (!write_ui_frame(&e)) {
                atomic_fetch_add(&s_tx_failures, 1);
                if (e.kind == UI_STATE) {
                    // A newer state already in the mailbox supersedes this one.
                    xQueueSend(s_latest_state, &e, 0);
                } else if (!xQueueSendToFront(s_events, &e, 0)) {
                    atomic_fetch_add(&s_dropped_actions, 1);
                }
                vTaskDelay(1);
            }
            continue;
        }
        // A preview can occupy at most one chunk before we check control traffic again.
        if (preview.pixels || xQueueReceive(s_previews, &preview, 0)) {
            if (!preview_chunk(&preview)) {
                preview.pixels = NULL;
                atomic_store(&s_preview_busy, false);
            }
            continue;
        }
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
    }
}

void usb_link_get_tx_stats(uint32_t *failures, uint32_t *dropped)
{
    *failures = atomic_load(&s_tx_failures);
    *dropped = atomic_load(&s_dropped_actions);
}

static void preview_task(void *unused)
{
    (void)unused;
    for (;;) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        uint32_t seq = atomic_load(&s_request);
        if (!seq) continue;
        bool expected = false;
        if (!atomic_compare_exchange_strong(&s_preview_busy, &expected, true)) {
            continue;
        }
        if (!s_preview_buf) {
            s_preview_buf = heap_caps_malloc(BSP_PREVIEW_PIXELS * sizeof(uint16_t),
                                             MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        }
        preview_t p = {.seq = seq, .offset = 0, .pixels = s_preview_buf};
        if (s_preview_buf && bsp_display_preview(s_preview_buf) &&
            xQueueSend(s_previews, &p, 0) == pdTRUE) {
            xTaskNotifyGive(s_writer);
        } else {
            atomic_store(&s_preview_busy, false);
        }
    }
}

void usb_link_preview(uint32_t seq)
{
    if (!atomic_load(&s_ready)) return;
    if (!s_preview_task && xTaskCreate(preview_task, "usb_preview", 3584, NULL, 2, &s_preview_task) != pdPASS)
        return;
    atomic_store(&s_request, seq);
    xTaskNotifyGive(s_preview_task);
}

void usb_link_prepare_reboot(void)
{
    reply((reply_t){.reboot = true});
}

esp_err_t usb_link_init(void)
{
    s_reply_lock = xSemaphoreCreateMutexStatic(&s_reply_lock_buf);
    s_reply_done = xSemaphoreCreateBinaryStatic(&s_reply_done_buf);
    s_events = xQueueCreate(32, sizeof(ui_event_t));
    s_latest_state = xQueueCreate(1, sizeof(ui_event_t));
    s_replies = xQueueCreate(1, sizeof(reply_t));
    s_previews = xQueueCreate(1, sizeof(preview_t));
    ESP_RETURN_ON_FALSE(s_reply_lock && s_reply_done && s_events && s_latest_state && s_replies && s_previews,
                        ESP_ERR_NO_MEM, TAG, "USB queues");
    const tinyusb_config_t tusb_cfg = TINYUSB_DEFAULT_CONFIG();
    ESP_RETURN_ON_ERROR(tinyusb_driver_install(&tusb_cfg), TAG, "安装 TinyUSB 驱动失败");

    ESP_RETURN_ON_FALSE(xTaskCreate(receive_task, "usb_session", 6144, NULL, 5, &s_rx_task) == pdPASS,
                        ESP_ERR_NO_MEM, TAG, "USB session task");
    const tinyusb_config_cdcacm_t acm_cfg = {
        .cdc_port = TINYUSB_CDC_ACM_0,
        .callback_rx = &cdc_rx_callback,
        .callback_rx_wanted_char = NULL,
        .callback_line_state_changed = NULL,
        .callback_line_coding_changed = NULL,
    };
    ESP_RETURN_ON_ERROR(tinyusb_cdcacm_init(&acm_cfg), TAG, "初始化 TinyUSB CDC ACM 失败");

    ESP_RETURN_ON_FALSE(xTaskCreate(tx_task, "usb_tx", 4096, NULL, 4, &s_writer) == pdPASS,
                        ESP_ERR_NO_MEM, TAG, "USB writer");
    atomic_store(&s_ready, true);
    ESP_LOGI(TAG, "USB 监控数据通道已就绪（请将电脑连接至丝印 \"USB\" Type-C 口，免驱 CDC 串口）");
    return ESP_OK;
}
