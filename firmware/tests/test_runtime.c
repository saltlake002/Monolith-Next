#include "comm/wire.h"
#include "core/ai_store.h"
#include <string.h>
#include "ui/motion.h"
#include "vectors.h"
#define FRAME_PLAN_EMBEDDED
#include "test_frame_plan.c"
#include "../components/bsp_display/src/perf_window.h"

int test_runtime(void)
{
    CHECK(test_frame_plan() == 0);
    ai_store_init();
    ai_snapshot_t ai;
    ai_store_push_beacon(AI_STATE_READY, 0, 0, AI_STATE_READY, 2, AI_STATE_ATTN, 3,
                         0, 0, NULL, NULL, "OLD ALERT");
    CHECK(ai_store_has_attention());
    ai_store_ack_local();
    ai_store_get_snapshot(&ai);
    CHECK(ai.acked && !ai_store_has_attention() && !strcmp(ai.headline, "AI STANDBY"));
    CHECK(ai.beacon_state == AI_STATE_STANDBY && ai.agy_state == AI_STATE_STANDBY &&
          ai.codex_state == AI_STATE_STANDBY);
    ai_store_push_beacon(AI_STATE_ATTN, 1, 5, AI_STATE_ATTN, 0, AI_STATE_WORKING, 0,
                         0, 0, NULL, NULL, "NEW ALERT");
    CHECK(ai_store_has_attention());
    ai_store_ack_local();
    ai_store_get_snapshot(&ai);
    CHECK(ai.beacon_state == AI_STATE_WORKING && ai.codex_state == AI_STATE_WORKING &&
          ai.agy_state == AI_STATE_STANDBY && !strcmp(ai.headline, "CODEX RUNNING"));
    ai_store_push_beacon(AI_STATE_WORKING, 1, 6, AI_STATE_STANDBY, 0, AI_STATE_WORKING, 0,
                         0, 0, NULL, NULL, "COMPILING");
    ai_store_ack_local();
    ai_store_get_snapshot(&ai);
    CHECK(ai.active_cnt == 1 && ai.run_sec == 6 && !strcmp(ai.headline, "COMPILING"));
    perf_window_t window = {0};
    CHECK(perf_percentile(&window, 95) == 0);
    perf_push(&window, 999999);
    for (unsigned i = PERF_WINDOW; i; --i) perf_push(&window, i);
    perf_sort(&window);
    CHECK(window.count == 120 && perf_percentile(&window, 50) == 60);
    CHECK(perf_percentile(&window, 95) == 114 && perf_percentile(&window, 100) == 120);
    wire_rx_t rx = {0};
    const struct {
        const uint8_t *frame;
        size_t size;
        uint8_t ch;
        uint16_t kind;
        uint32_t seq;
    } vecs[] = {
        {Heartbeat,       sizeof Heartbeat,       WIRE_HEARTBEAT_CHANNEL,    WIRE_HEARTBEAT,    42},
        {Scene,           sizeof Scene,           WIRE_SCENE_CHANNEL,        WIRE_SCENE,        42},
        {Telemetry,       sizeof Telemetry,       WIRE_TELEMETRY_CHANNEL,    WIRE_TELEMETRY,    42},
        {Artwork,         sizeof Artwork,         WIRE_ARTWORK_CHANNEL,      WIRE_ARTWORK,      42},
        {X5CmdTheme,      sizeof X5CmdTheme,      WIRE_CMD_C_CHANNEL,        WIRE_CMD_C,        42},
        {X5CmdAiQuota,    sizeof X5CmdAiQuota,    WIRE_CMD_AI_QUOTA_CHANNEL, WIRE_CMD_AI_QUOTA, 42},
        {X5CmdAiUsageBig, sizeof X5CmdAiUsageBig, WIRE_CMD_AI_USAGE_CHANNEL, WIRE_CMD_AI_USAGE, 42},
        {X5EvtState,      sizeof X5EvtState,      WIRE_EVT_STATE_CHANNEL,    WIRE_EVT_STATE,    0},
        {X5EvtAct,        sizeof X5EvtAct,        WIRE_EVT_ACT_CHANNEL,      WIRE_EVT_ACT,      0},
    };
    for (size_t i = 0; i < sizeof(vecs) / sizeof(vecs[0]); i++) {
        CHECK(wire_feed(&rx, '$') == WIRE_TEXT);
        for (size_t j = 0; j < vecs[i].size; ++j) {
            CHECK(wire_feed(&rx, vecs[i].frame[j]) == (j + 1 == vecs[i].size ? WIRE_DONE : WIRE_MORE));
        }
        CHECK(rx.data[3] == vecs[i].ch);
        CHECK(wire_u16(rx.data + 4) == vecs[i].kind);
        CHECK(wire_u32(rx.data + 8) == vecs[i].seq);
        if (i == 1) CHECK(wire_decode_scene(rx.data + 16).preferred == 3);
        if (i == 2) CHECK(wire_decode_telemetry(rx.data + 16).fps_1p_low == 13);
        if (i == 3) CHECK(rx.data[16 + WIRE_ARTWORK_SIZE + 127] == 255);
        for (size_t j = 0; j < vecs[i].size; ++j) {
            wire_result_t r = wire_feed(&rx, vecs[i].frame[j] ^ (j == 10));
            if (j + 1 == vecs[i].size) CHECK(r == WIRE_BAD);
        }
    }
    // Verify 16-bit kind > 255 passes and non-zero reserved flags fail.
    uint8_t hi_kind_raw[20] = {'M', 'O', WIRE_VERSION, 1, 0x03, 0x02, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0};
    uint32_t hi_crc = wire_crc(hi_kind_raw, 16);
    memcpy(hi_kind_raw + 16, &hi_crc, 4);
    wire_feed(&rx, 254);
    for (size_t i = 0; i < sizeof(hi_kind_raw); i++) {
        uint8_t b = hi_kind_raw[i];
        if (b >= 253) {
            wire_feed(&rx, 253);
            b ^= 32;
        }
        wire_feed(&rx, b);
    }
    CHECK(wire_feed(&rx, 255) == WIRE_DONE && wire_u16(rx.data + 4) == 0x0203U);
    hi_kind_raw[6] = 1;
    hi_crc = wire_crc(hi_kind_raw, 16);
    memcpy(hi_kind_raw + 16, &hi_crc, 4);
    wire_feed(&rx, 254);
    for (size_t i = 0; i < sizeof(hi_kind_raw); i++) {
        uint8_t b = hi_kind_raw[i];
        if (b >= 253) {
            wire_feed(&rx, 253);
            b ^= 32;
        }
        wire_feed(&rx, b);
    }
    CHECK(wire_feed(&rx, 255) == WIRE_BAD);
    wire_feed(&rx, 254);
    for (int i = 0; i < 3000; ++i) wire_feed(&rx, 0);
    CHECK(wire_feed(&rx, 255) == WIRE_BAD);
    wire_feed(&rx, 254);
    wire_feed(&rx, 253);
    wire_result_t result = WIRE_BAD;
    for (size_t i = 0; i < sizeof Scene; ++i) result = wire_feed(&rx, Scene[i]);
    CHECK(result == WIRE_DONE);
    lv_anim_t anim = {.start_value = -100, .end_value = -440};
    motion_reset();
    motion_sample(1000, -50);
    motion_sample(11000, -100);
    motion_configure(&anim, 12000);
    CHECK(anim.duration >= 105 && anim.duration <= 250);
    int last = anim.start_value;
    for (anim.act_time = 0; anim.act_time <= anim.duration; anim.act_time++) {
        int x = anim.path_cb(&anim);
        CHECK(x <= last && x >= anim.end_value);
        last = x;
    }
    CHECK(last == anim.end_value);
    return 0;
}
