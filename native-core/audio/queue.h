#pragma once
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    char id[256];
    char name[256];
    int is_default;
    int active;
} pcm_device_info;

typedef struct {
    char device_id[256];
    char device_name[256];
    uint32_t sample_rate;
    uint32_t bits;
    uint32_t channels;
    int exclusive;
    int device_fallback;
    char exclusive_fallback[32];
} pcm_output_info;

void* pcm_queue_new(uint32_t rate,uint32_t channels,uint32_t bits,float volume);
void* pcm_queue_new_ex(uint32_t rate,uint32_t channels,uint32_t bits,float volume,const char* device_id,int exclusive,pcm_output_info* out_info);
int pcm_list_devices(pcm_device_info* out,int max_devices);
void pcm_queue_info(void* queue,pcm_output_info* out_info);
int pcm_queue_write(void* queue,const void* data,uint32_t bytes);
int pcm_queue_pause(void* queue,int pause);
int pcm_queue_volume(void* queue,float volume);
double pcm_queue_position(void* queue);
double pcm_queue_hardware_rate();
int pcm_queue_start(void* queue);
void pcm_queue_abort(void* queue);
double pcm_queue_close(void* queue);
double pcm_queue_get_volume(void* queue);
void pcm_queue_stats(void* queue,uint64_t* underruns,uint64_t* queued,uint64_t* capacity);
#ifdef __cplusplus
}
#endif
