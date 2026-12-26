#pragma once
#include "lvgl.h"
#include "core/ai_store.h"
#include "core/telemetry_model.h"
typedef void (*scene_action_t)(const char *);
void scenes_create(lv_obj_t **parents, uint8_t face, scene_action_t action);
void scenes_select_face(uint8_t face);
void scenes_update_face(const telemetry_snapshot_t *tel);
void scenes_refresh(const telemetry_snapshot_t *tel, const ai_snapshot_t *ai,
                    uint8_t active, bool sync, bool (*frozen)(uint8_t));
void scenes_tick(uint8_t active, float dt, const ai_snapshot_t *ai);
uint32_t scenes_period(uint8_t active, int64_t now, uint32_t frame, uint32_t idle);
