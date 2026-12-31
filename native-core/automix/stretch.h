#pragma once
#ifdef __cplusplus
extern "C" {
#endif
int am_glide(const float *src, int frames, float *dst, int target,
             int rate, int channels, double initial, double final);
#ifdef __cplusplus
}
#endif
