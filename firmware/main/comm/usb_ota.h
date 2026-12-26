// -*- coding: utf-8 -*-
// 免拔线 USB 2.0 高速 CDC 分区 OTA 引擎（4KB 流控分块 + 硬件 SHA-256 校验 + 失败自动回滚）
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef void (*usb_ota_progress_fn_t)(bool active, uint8_t pct, const char *status_text);
typedef void (*usb_ota_pre_reboot_fn_t)(void);

void usb_ota_init(usb_ota_progress_fn_t progress_fn);

/**
 * @brief 注册 OTA 完成、调用 esp_restart() 前的优雅卸载钩子（关背光降功耗 + 断开 USB）。
 */
void usb_ota_set_pre_reboot_cb(usb_ota_pre_reboot_fn_t fn);

/**
 * @brief 启动 USB OTA 会话（收到校验通过的 $OTA_BEGIN,<size>,<sha256> 后调用）。
 */
bool usb_ota_begin(uint32_t total_size, const char *expected_sha256_hex);

/**
 * @brief 当前是否处于二进制 OTA 接收态。
 */
bool usb_ota_is_active(void);

/**
 * @brief 喂入带精确偏移校验的 X5 OTA_DATA 分片（正交多路复用，不阻塞常规监控帧）。
 */
bool usb_ota_feed_chunk(uint32_t offset, const uint8_t *data, size_t len);

/** Confirm a pending image only after local self-tests, or try rollback. */
bool usb_ota_finish_boot(bool healthy);
bool usb_ota_boot_ready(void);

/**
 * @brief 获取当前运行的分区名（例如 "ota_0" / "ota_1" / "factory"）。
 */
const char *usb_ota_running_partition_label(void);

#ifdef __cplusplus
}
#endif
