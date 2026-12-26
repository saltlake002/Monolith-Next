#include "motion.h"
#include <math.h>

// iOS 级临界阻尼弹簧物理参数（拖动速度采样环 + 零断层初速度无缝继承）
#define DRAG_HIST_MAX  8
typedef struct {
    int64_t ts_us;
    int32_t val; // 与 lv_anim_t 坐标系一致：val = -scroll_x
} drag_sample_t;

typedef struct {
    float x0;       // start_value - end_value
    float v0;       // 初速度（px/s，与 anim 坐标系同号）
    float omega;    // 固有角频率（rad/s）
    float end_val;  // 目标值
    float dur_s;    // 动画时长（s）
    float tail_err; // x(dur_s) 残差，用 u^2 平滑归零（t=0 处一阶导为 0，不破坏初速度）
    bool  clamp_bounds;
} swipe_spring_t;

static drag_sample_t s_drag_hist[DRAG_HIST_MAX] = {0};
static uint8_t s_drag_hist_head = 0;
static uint8_t s_drag_hist_cnt = 0;
static swipe_spring_t s_spring = {0};

void motion_sample(int64_t ts_us, int32_t val)
{
    if (s_drag_hist_cnt > 0) {
        const uint8_t prev = (uint8_t)((s_drag_hist_head + DRAG_HIST_MAX - 1U) % DRAG_HIST_MAX);
        if (ts_us <= s_drag_hist[prev].ts_us) {
            s_drag_hist[prev].val = val;
            return;
        }
    }
    s_drag_hist[s_drag_hist_head].ts_us = ts_us;
    s_drag_hist[s_drag_hist_head].val = val;
    s_drag_hist_head = (uint8_t)((s_drag_hist_head + 1U) % DRAG_HIST_MAX);
    if (s_drag_hist_cnt < DRAG_HIST_MAX) {
        s_drag_hist_cnt++;
    }
}

static float drag_hist_velocity_px_s(int64_t now_us)
{
    if (s_drag_hist_cnt < 2) {
        return 0.0f;
    }
    uint8_t newest_idx = (uint8_t)((s_drag_hist_head + DRAG_HIST_MAX - 1U) % DRAG_HIST_MAX);
    uint8_t avail = s_drag_hist_cnt;
    drag_sample_t newest = s_drag_hist[newest_idx];
    // 超过 70ms 无拖动（例如手指悬停停住或底部 Dock 按钮触发），初速度归零
    if ((now_us - newest.ts_us) > 70000LL) {
        return 0.0f;
    }

    // 电容屏指腹抬离去噪：离屏最后 <16ms 若瞬时速度骤降至前一段的 35% 以下，跳过该抬手减速尾点
    if (avail >= 3) {
        const uint8_t p1_idx = (uint8_t)((newest_idx + DRAG_HIST_MAX - 1U) % DRAG_HIST_MAX);
        const uint8_t p2_idx = (uint8_t)((newest_idx + DRAG_HIST_MAX - 2U) % DRAG_HIST_MAX);
        const int64_t dt_last = newest.ts_us - s_drag_hist[p1_idx].ts_us;
        const int64_t dt_prev = s_drag_hist[p1_idx].ts_us - s_drag_hist[p2_idx].ts_us;
        if (dt_last > 0 && dt_last <= 16000LL && dt_prev >= 2000LL && dt_prev <= 40000LL) {
            const float v_last = fabsf((float)(newest.val - s_drag_hist[p1_idx].val)) * 1e6f / (float)dt_last;
            const float v_prev = fabsf((float)(s_drag_hist[p1_idx].val - s_drag_hist[p2_idx].val)) * 1e6f / (float)dt_prev;
            if (v_prev > 250.0f && v_last < v_prev * 0.35f) {
                newest_idx = p1_idx;
                newest = s_drag_hist[newest_idx];
                avail--;
            }
        }
    }

    // 优先在 20~65ms 窗口内取参考点，既滤除单帧微抖，又完整保留甩屏瞬时速度
    int ref_idx = -1;
    for (uint8_t k = 1; k < avail; k++) {
        const uint8_t idx = (uint8_t)((newest_idx + DRAG_HIST_MAX - k) % DRAG_HIST_MAX);
        const int64_t dt = newest.ts_us - s_drag_hist[idx].ts_us;
        if (dt > 85000LL) break;
        ref_idx = (int)idx;
        if (dt >= 24000LL) break;
    }
    if (ref_idx < 0) {
        return 0.0f;
    }

    const int64_t dt = newest.ts_us - s_drag_hist[ref_idx].ts_us;
    if (dt < 2000LL) {
        return 0.0f;
    }
    float v = (float)(newest.val - s_drag_hist[ref_idx].val) * 1000000.0f / (float)dt;
    if (v > 7500.0f) v = 7500.0f;
    if (v < -7500.0f) v = -7500.0f;
    return v;
}

static int32_t spring_scroll_path_cb(const lv_anim_t *a)
{
    if (a->duration <= 0 || a->act_time >= a->duration) {
        return a->end_value;
    }
    if (a->act_time <= 0) {
        return a->start_value;
    }
    const float t = (float)a->act_time * 0.001f;
    const float u = (float)a->act_time / (float)a->duration;
    const float w = s_spring.omega;
    const float x = expf(-w * t) * (s_spring.x0 + (s_spring.v0 + w * s_spring.x0) * t);
    const float val = s_spring.end_val + x - (u * u * s_spring.tail_err);
    int32_t res = (int32_t)lroundf(val);
    if (s_spring.clamp_bounds) {
        const int32_t lo = LV_MIN(a->start_value, a->end_value);
        const int32_t hi = LV_MAX(a->start_value, a->end_value);
        res = LV_CLAMP(lo, res, hi);
    }
    return res;
}

void motion_configure(lv_anim_t *a, int64_t now)
{
    if (a == NULL) return;

    const float x0 = (float)(a->start_value - a->end_value);
    const float dist = fabsf(x0);
    if (dist < 1.0f) {
        s_drag_hist_cnt = 0;
        lv_anim_set_duration(a, 1);
        return;
    }

    float v0 = drag_hist_velocity_px_s(now);
    s_drag_hist_cnt = 0; // 单次消费，防止后续按钮切页复用旧手势速度

    // 对标 iOS SpringBoard / UIScrollView 分页（response≈0.30s, ζ=1.0 临界阻尼）与 Android ViewPager2：
    // 基础角频率 20 rad/s（~240ms 干脆落位），快甩时自适应提频至 42 rad/s（最快 105ms 极速切屏），
    // 不强行砍初速度、不拖长尾、不穿页过冲
    float omega = 20.0f;
    bool clamp_bounds = true;
    const float abs_v = fabsf(v0);
    if (v0 * x0 < 0.0f) {
        if (abs_v > 800.0f) {
            omega += (abs_v - 800.0f) * 0.004f;
        }
        const float need_w = abs_v / fmaxf(dist, 40.0f);
        if (need_w > omega) {
            omega = need_w;
        }
        if (omega > 42.0f) {
            omega = 42.0f;
        }
        const float max_v = omega * dist;
        if (abs_v > max_v) {
            v0 = (v0 > 0.0f) ? max_v : -max_v;
        }
    } else if (v0 * x0 > 0.0f) {
        const float max_rev = 420.0f;
        if (abs_v > max_rev) {
            v0 = (v0 > 0.0f) ? max_rev : -max_rev;
        }
        clamp_bounds = false;
    }

    float dur_s = 4.6f / omega;
    if (dur_s < 0.105f) dur_s = 0.105f;
    if (dur_s > 0.250f) dur_s = 0.250f;

    const float tail = expf(-omega * dur_s) * (x0 + (v0 + omega * x0) * dur_s);
    s_spring.x0 = x0;
    s_spring.v0 = v0;
    s_spring.omega = omega;
    s_spring.end_val = (float)a->end_value;
    s_spring.dur_s = dur_s;
    s_spring.tail_err = tail;
    s_spring.clamp_bounds = clamp_bounds;

    lv_anim_set_duration(a, (uint32_t)lroundf(dur_s * 1000.0f));
    lv_anim_set_path_cb(a, spring_scroll_path_cb);
}

void motion_reset(void)
{
    s_drag_hist_cnt = 0;
}
