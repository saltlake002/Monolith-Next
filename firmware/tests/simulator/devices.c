// Deterministic QEMU data sources. JPEG hardware and files are not emulated.
#include "core/audio_store.h"
#include "core/gallery_store.h"

static bool playing=true, muted=false;
static uint8_t volume=36;
void audio_store_get_snapshot(audio_snapshot_t *a)
{
    *a = (audio_snapshot_t){.playing=playing, .muted=muted, .live=true, .volume_pct=volume,
        .title="After Hours", .artist="Monolith", .source="WASAPI",
        .pos_sec=88, .dur_sec=241, .media_version=1, .vu_l=0.6f, .vu_r=0.5f};
    for (int i=0; i<AUDIO_BAND_COUNT; ++i) a->peaks[i]=a->bands[i]=playing?((i*7)%24)/25.f:0;

}
void audio_store_toggle_local_play(void) {playing=!playing;}
void audio_store_toggle_local_mute(void) {muted=!muted;}
void audio_store_set_local_volume(uint8_t pct) {volume=pct;}
bool audio_store_copy_art_jpeg(uint8_t *a, size_t b, size_t *c, uint32_t *d) { return false; }
bool audio_store_build_np_bmp_a8(uint8_t *a,size_t b,lv_image_dsc_t *c,uint32_t *d) { return false; }
void gallery_store_get_info(gallery_info_t *out) { *out=(gallery_info_t){.mounted=true, .version=1}; }
void gallery_store_get_time(gallery_time_t *out) { *out=(gallery_time_t){true,2026,12,14,15,27,36,1}; }
bool gallery_request(uint8_t n) {return false;}
int gallery_take(lv_image_dsc_t *img,uint16_t *n,uint16_t *fps) {return -1;}
void gallery_clip_release_ram(void) {}
uint8_t *gallery_hw_jpeg_alloc_output(size_t n,size_t *cap) {return NULL;}
bool gallery_hw_jpeg_decode_mem(const uint8_t *p,size_t n,uint8_t *buf,size_t cap,
                                uint16_t w,uint16_t h,lv_image_dsc_t *img) {return false;}
bool gallery_clip_present(uint16_t n,lv_image_dsc_t *img) {return false;}

void audio_images_poll(const audio_snapshot_t *s,const lv_image_dsc_t **a,const lv_image_dsc_t **b)
{
    *a=*b=NULL;
}
