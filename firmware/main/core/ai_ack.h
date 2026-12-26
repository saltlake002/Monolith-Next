#pragma once

#include "ai_store.h"
#include <string.h>

// Apply the tap before the next USB response, including in the live simulator.
// Caller owns the snapshot or holds the store lock.
static inline void ai_ack_snapshot(ai_snapshot_t *ai)
{
    ai->acked = true;
    if (ai->agy_state == AI_STATE_READY || ai->agy_state == AI_STATE_ATTN)
        ai->agy_state = AI_STATE_STANDBY;
    if (ai->codex_state == AI_STATE_READY || ai->codex_state == AI_STATE_ATTN)
        ai->codex_state = AI_STATE_STANDBY;
    if (ai->beacon_state == AI_STATE_READY || ai->beacon_state == AI_STATE_ATTN) {
        bool agy = ai->agy_state == AI_STATE_WORKING;
        bool codex = ai->codex_state == AI_STATE_WORKING;
        ai->beacon_state = agy || codex || ai->active_cnt ? AI_STATE_WORKING : AI_STATE_STANDBY;
        const char *text = agy && codex ? "AGY + CODEX RUNNING" :
                           agy ? "ANTIGRAVITY RUNNING" :
                           codex ? "CODEX RUNNING" :
                           ai->active_cnt ? "AI RUNNING" : "AI STANDBY";
        size_t n = strlen(text);
        if (n < sizeof ai->headline) memcpy(ai->headline, text, n + 1);
    }
    ai->version++;
}
