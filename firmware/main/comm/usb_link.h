// -*- coding: utf-8 -*-
#pragma once

#include <stddef.h>
#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

void usb_link_reset_session(void);
void usb_link_preview(uint32_t seq);
void usb_link_get_tx_stats(uint32_t *failures, uint32_t *dropped);

/**
 * @brief 启动开发板丝印 "USB" 口的 TinyUSB CDC ACM 虚拟串口，接收电脑端硬件监控数据。
 */
esp_err_t usb_link_init(void);

/**
 * @brief 通过 USB CDC 发送原始文本响应（仅用于 $PONG 握手响应）。
 */
void usb_link_send(const char *data, size_t len);

/**
 * @brief 结构化事件发送接口：直接编码为 X5 二进制帧。
 */
// Nonblocking LVGL events. true means queued, with retries owned by the USB worker.
bool usb_link_emit_applied(uint32_t seq, uint8_t preferred, uint8_t mode, uint8_t face, bool dim);
bool usb_link_emit_state(uint8_t face, uint8_t brightness, bool light, bool rot180, uint8_t mode);
void usb_link_emit_action(const char *action_cmd);
void usb_link_emit_asset_ok(uint32_t seq);
void usb_link_emit_gal_list(uint16_t mask, bool clip);
void usb_link_emit_gal_ready(uint32_t chunk_size, uint8_t slot);
void usb_link_emit_gal_ack(uint32_t offset);
void usb_link_emit_gal_ok(uint8_t slot, uint8_t count);
void usb_link_emit_gal_simple(uint16_t kind);
void usb_link_emit_gal_err(const char *reason);
void usb_link_emit_ota_ready(uint32_t chunk_size, const char *slot_label);
void usb_link_emit_ota_ack(uint32_t offset);
void usb_link_emit_ota_ok(const char *slot_label);
void usb_link_emit_ota_err(const char *reason);
void usb_link_emit_perf(const char *const *fields, size_t count);

/**
 * @brief 软重启前冲刷 CDC 发送队列并主动断开 USB D+ 上拉，避免 Windows usbser.sys 残留句柄。
 */
void usb_link_prepare_reboot(void);

#ifdef __cplusplus
}
#endif
