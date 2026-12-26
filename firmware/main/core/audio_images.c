#include "audio_store.h"
#include "gallery_store.h"
#include "esp_heap_caps.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include <stdatomic.h>

typedef struct {
    uint32_t generation, art, text;
    bool cover, title;
} image_request_t;

typedef struct {
    lv_image_dsc_t cover, title;
    uint8_t *rgb, *alpha;
    size_t capacity;
    bool has_cover, has_title;
} images_t;

static images_t buffers[2];
static unsigned front;
static image_request_t wanted;
static QueueHandle_t requests;
static atomic_uint finished;

static void prepare_images(void *unused)
{
    (void)unused;
    uint8_t *jpeg = NULL;
    image_request_t request;
    for (;;) {
        if (!xQueueReceive(requests, &request, portMAX_DELAY)) continue;
        // The UI swaps only after the last submitted generation has completed.
        images_t *dst = &buffers[front ^ 1];
        dst->has_cover = dst->has_title = false;
        uint32_t ver;
        if (request.cover) {
            if (!jpeg) jpeg = heap_caps_malloc(AUDIO_ART_MAX_BYTES, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
            if (!dst->rgb) dst->rgb = gallery_hw_jpeg_alloc_output(144 * 144 * 2 + 4096, &dst->capacity);
            size_t size;
            dst->has_cover = jpeg && dst->rgb &&
                audio_store_copy_art_jpeg(jpeg, AUDIO_ART_MAX_BYTES, &size, &ver) && ver == request.art &&
                gallery_hw_jpeg_decode_mem(jpeg, size, dst->rgb, dst->capacity, 144, 144, &dst->cover);
        }
        if (request.title) {
            const size_t cap = AUDIO_NP_BMP_W * AUDIO_NP_BMP_H;
            if (!dst->alpha) dst->alpha = heap_caps_malloc(cap, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
            dst->has_title = dst->alpha &&
                audio_store_build_np_bmp_a8(dst->alpha, cap, &dst->title, &ver) && ver == request.text;
        }
        atomic_store(&finished, request.generation);
    }
}

void audio_images_poll(const audio_snapshot_t *snap, const lv_image_dsc_t **cover,
                       const lv_image_dsc_t **title)
{
    static uint32_t applied;
    // A clear takes effect immediately. Otherwise keep the last published image
    // visible until its replacement is ready, even across superseded requests.
    if (!snap->has_art) buffers[front].has_cover = false;
    if (!snap->has_np_bmp) buffers[front].has_title = false;
    *cover = buffers[front].has_cover ? &buffers[front].cover : NULL;
    *title = buffers[front].has_title ? &buffers[front].title : NULL;
    if (wanted.art != snap->art_version || wanted.text != snap->np_bmp_version ||
        wanted.cover != snap->has_art || wanted.title != snap->has_np_bmp) {
        if (!requests) {
            if (!snap->has_art && !snap->has_np_bmp) return;
            requests = xQueueCreate(1, sizeof(wanted));
            if (!requests) return;
            if (xTaskCreate(prepare_images, "audio_images", 4096, NULL, 3, NULL) != pdPASS) {
                vQueueDelete(requests);
                requests = NULL;
                return;
            }
        }
        wanted = (image_request_t){wanted.generation + 1, snap->art_version, snap->np_bmp_version,
                                   snap->has_art, snap->has_np_bmp};
        xQueueOverwrite(requests, &wanted);
    }
    if (applied == wanted.generation || atomic_load(&finished) != wanted.generation) return;
    front ^= 1;
    applied = wanted.generation;
    *cover = buffers[front].has_cover ? &buffers[front].cover : NULL;
    *title = buffers[front].has_title ? &buffers[front].title : NULL;
}
