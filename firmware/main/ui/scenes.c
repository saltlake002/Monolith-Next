#include "scenes.h"
#include "ui_theme.h"
#include "widgets/ui_dock.h"
#include "face_avionics.h"
#include "face_braun.h"
#include "face_matrix.h"
#include "face_swiss.h"
#include "mode_ai_beacon.h"
#include "mode_ai_stats.h"
#include "mode_audio.h"
#include "mode_gallery.h"

#define UI_WATCHFACE_COUNT 4
static lv_obj_t *s_mon_faces[UI_WATCHFACE_COUNT];
static uint8_t active_face;
static const struct {
    void (*create)(lv_obj_t *);
    void (*update)(const telemetry_snapshot_t *);
} faces[UI_WATCHFACE_COUNT] = {
    {face_swiss_create, face_swiss_update}, {face_braun_create, face_braun_update},
    {face_matrix_create, face_matrix_update}, {face_avionics_create, face_avionics_update}
};

void scenes_select_face(uint8_t face_idx)
{
    active_face = face_idx;
    for (uint8_t i = 0; i < UI_WATCHFACE_COUNT; i++) {
        if (s_mon_faces[i] == NULL) continue;
        if (i == face_idx) {
            lv_obj_clear_flag(s_mon_faces[i], LV_OBJ_FLAG_HIDDEN);
        } else {
            lv_obj_add_flag(s_mon_faces[i], LV_OBJ_FLAG_HIDDEN);
        }
    }
}

void scenes_update_face(const telemetry_snapshot_t *tel)
{
    faces[active_face].update(tel);
}

static void create_monitor(lv_obj_t *parent, scene_action_t action)
{
    (void)action;
    // Tile 0: MON 模态，内嵌 4 套完整表盘容器（仅当前激活表盘可见，零重建瞬切）
    for (uint8_t i = 0; i < UI_WATCHFACE_COUNT; i++) {
        lv_obj_t *cont = lv_obj_create(parent);
        lv_obj_set_pos(cont, 0, 0);
        lv_obj_set_size(cont, UI_SCREEN_W, UI_CONTENT_H);
        lv_obj_set_style_bg_color(cont, UI_COLOR_BG, 0);
        lv_obj_set_style_bg_opa(cont, LV_OPA_COVER, 0);
        lv_obj_set_style_border_width(cont, 0, 0);
        lv_obj_set_style_radius(cont, 0, 0);
        lv_obj_set_style_pad_all(cont, 0, 0);
        lv_obj_clear_flag(cont, LV_OBJ_FLAG_SCROLLABLE);
        s_mon_faces[i] = cont;
    }

    for (unsigned i = 0; i < UI_WATCHFACE_COUNT; ++i) faces[i].create(s_mon_faces[i]);
}

static void create_ai(lv_obj_t *parent, scene_action_t action)
{
    const mode_ai_beacon_callbacks_t cb = {.on_action = action};
    mode_ai_beacon_create(parent, &cb);
}

static void create_gallery(lv_obj_t *parent, scene_action_t action) { (void)action; mode_gallery_create(parent); }
static void create_tokens(lv_obj_t *parent, scene_action_t action) { (void)action; mode_ai_stats_create(parent); }

typedef struct {
    const telemetry_snapshot_t *tel;
    const ai_snapshot_t *ai;
    bool visible;
} view_t;

static void monitor(const view_t *v) { scenes_update_face(v->tel); }
static void audio(const view_t *v)
{
    audio_snapshot_t audio_data;
    audio_store_get_snapshot(&audio_data);
    mode_audio_update(&audio_data, v->tel);
}
static void gallery(const view_t *v) { mode_gallery_update(v->tel, v->visible); }
static void beacon(const view_t *v) { mode_ai_beacon_update(v->ai, v->tel); }
static void tokens(const view_t *v) { mode_ai_stats_update(v->ai, v->tel); }

// Order is the stable USB/Dock ID. Frozen trees must match the exact snapshot
// revision until landing, even when the underlying model keeps advancing.
static const struct {
    void (*create)(lv_obj_t *, scene_action_t);
    void (*update)(const view_t *);
    void (*tick)(float, const ai_snapshot_t *);
    uint32_t (*deadline)(uint32_t, int64_t);
    bool animated;
} registry[] = {
    {create_monitor, monitor, NULL, NULL, false},
    {mode_audio_create, audio, NULL, NULL, true},
    {create_gallery, gallery, NULL, mode_gallery_next_tick_ms, false},
    {create_ai, beacon, mode_ai_beacon_tick, NULL, true},
    {create_tokens, tokens, NULL, NULL, false}
};
_Static_assert(sizeof(registry)/sizeof(registry[0]) == UI_DOCK_COUNT, "Dock/scene mismatch");

void scenes_create(lv_obj_t **parents, uint8_t face, scene_action_t action)
{
    for (unsigned i = 0; i < UI_DOCK_COUNT; i++) registry[i].create(parents[i], action);
    scenes_select_face(face);
}

void scenes_refresh(const telemetry_snapshot_t *tel, const ai_snapshot_t *ai,
                    uint8_t active, bool sync, bool (*frozen)(uint8_t))
{
    for (uint8_t i = 0; i < UI_DOCK_COUNT; ++i) {
        if (i != active && (!sync || (frozen && frozen(i)))) continue;
        const view_t v = {tel, ai, i == active};
        registry[i].update(&v);
    }
}

void scenes_tick(uint8_t active, float dt, const ai_snapshot_t *ai)
{
    if (registry[active].tick) registry[active].tick(dt, ai);
}

uint32_t scenes_period(uint8_t active, int64_t now, uint32_t frame, uint32_t idle)
{
    if (registry[active].deadline) return registry[active].deadline(idle, now);
    return registry[active].animated ? frame : idle;
}
