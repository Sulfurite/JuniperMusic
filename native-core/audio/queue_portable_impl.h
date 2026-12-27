#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DECODING
#define MA_NO_ENCODING
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_NODE_GRAPH
#define MA_ENABLE_ONLY_SPECIFIC_BACKENDS
#ifdef _WIN32
#define MA_ENABLE_WASAPI
#else
#define MA_ENABLE_ALSA
#define MA_ENABLE_PULSEAUDIO
#endif
#include "miniaudio.h"
#include "queue.h"
#include <atomic>
#include <chrono>
#include <cstring>
#include <string>

namespace {

struct PCMQueue {
    ma_context context{};
    bool contextInit = false;
    ma_device device{};
    ma_pcm_rb ring{};
    pcm_output_info info{};
    uint32_t frameBytes = 0, rate = 0, capacityFrames = 0, startThreshold = 0;
    std::atomic<bool> started{false}, inputComplete{false}, paused{false}, aborted{false};
    std::atomic<uint64_t> completed{0}, underruns{0};
};

std::atomic<double> outputRate{0};

void copy_cstr(char* dst, size_t dstCap, const char* src) {
    if (!dst || dstCap == 0) return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    size_t len = std::strlen(src);
    if (len >= dstCap) len = dstCap - 1;
    std::memcpy(dst, src, len);
    dst[len] = '\0';
}

#ifdef _WIN32
// Clean UTF-16 (WASAPI ma_device_id.wasapi[64]) to UTF-8 encoding.
std::string encode_device_id(const ma_context& ctx, const ma_device_id& id) {
    (void)ctx;
    std::string out;
    out.reserve(96);
    for (size_t i = 0; i < 64 && id.wasapi[i] != 0; ++i) {
        uint32_t cp = static_cast<uint16_t>(id.wasapi[i]);
        if (cp >= 0xD800 && cp <= 0xDBFF && i + 1 < 64) {
            uint32_t low = static_cast<uint16_t>(id.wasapi[i + 1]);
            if (low >= 0xDC00 && low <= 0xDFFF) {
                cp = 0x10000 + (((cp - 0xD800) << 10) | (low - 0xDC00));
                ++i;
            }
        }
        if (cp < 0x80) {
            out.push_back(static_cast<char>(cp));
        } else if (cp < 0x800) {
            out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        } else if (cp < 0x10000) {
            out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        } else {
            out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        }
    }
    return out;
}
#else
std::string encode_device_id(const ma_context& ctx, const ma_device_id& id) {
    if (ctx.backend == ma_backend_pulseaudio) {
        return std::string(id.pulse, strnlen(id.pulse, sizeof(id.pulse)));
    }
    if (ctx.backend == ma_backend_alsa) {
        return std::string(id.alsa, strnlen(id.alsa, sizeof(id.alsa)));
    }
    return std::string();
}
#endif

uint32_t format_bits(ma_format f) {
    switch (f) {
    case ma_format_u8:
        return 8;
    case ma_format_s16:
        return 16;
    case ma_format_s24:
        return 24;
    case ma_format_s32:
    case ma_format_f32:
        return 32;
    default:
        return 0;
    }
}

const char* classify_exclusive_fallback(ma_result code) {
    switch (code) {
    case MA_BUSY:
    case MA_ALREADY_IN_USE:
        return "busy";
    case MA_ACCESS_DENIED:
        return "accessDenied";
    case MA_SHARE_MODE_NOT_SUPPORTED:
    case MA_FORMAT_NOT_SUPPORTED:
        return "unsupported";
    default:
        return "unavailable";
    }
}

void callback(ma_device* device, void* output, const void*, ma_uint32 frames) {
    auto q = static_cast<PCMQueue*>(device->pUserData);
    std::memset(output, 0, size_t(frames) * q->frameBytes);
    if (q->paused.load()) return;
    auto out = static_cast<unsigned char*>(output);
    while (frames) {
        ma_uint32 n = frames;
        void* input = nullptr;
        if (ma_pcm_rb_acquire_read(&q->ring, &n, &input) != MA_SUCCESS || !n) break;
        std::memcpy(out, input, size_t(n) * q->frameBytes);
        ma_pcm_rb_commit_read(&q->ring, n);
        q->completed.fetch_add(n);
        frames -= n;
        out += size_t(n) * q->frameBytes;
    }
    if (frames && q->started.load() && !q->inputComplete.load() && !q->aborted.load()) {
        q->underruns.fetch_add(1);
    }
}

} // namespace

int pcm_list_devices(pcm_device_info* out, int max_devices) {
    if (!out || max_devices <= 0) return 0;
    ma_context ctx{};
    if (ma_context_init(nullptr, 0, nullptr, &ctx) != MA_SUCCESS) {
        return 0;
    }
    ma_device_info* playbackInfos = nullptr;
    ma_uint32 playbackCount = 0;
    int written = 0;
    if (ma_context_get_devices(&ctx, &playbackInfos, &playbackCount, nullptr, nullptr) == MA_SUCCESS) {
        for (ma_uint32 i = 0; i < playbackCount && written < max_devices; ++i) {
            std::string id = encode_device_id(ctx, playbackInfos[i].id);
            if (id.empty()) continue;
            std::memset(&out[written], 0, sizeof(pcm_device_info));
            copy_cstr(out[written].id, sizeof(out[written].id), id.c_str());
            copy_cstr(out[written].name, sizeof(out[written].name), playbackInfos[i].name);
            out[written].is_default = playbackInfos[i].isDefault ? 1 : 0;
            out[written].active = 1;
            ++written;
        }
    }
    ma_context_uninit(&ctx);
    return written;
}

void* pcm_queue_new(uint32_t rate, uint32_t channels, uint32_t bits, float volume) {
    return pcm_queue_new_ex(rate, channels, bits, volume, "default", 0, nullptr);
}

void* pcm_queue_new_ex(uint32_t rate, uint32_t channels, uint32_t bits, float volume,
                       const char* device_id, int exclusive, pcm_output_info* out_info) {
    auto q = new PCMQueue;
    q->rate = rate;
    q->frameBytes = channels * (bits / 8);
    ma_format format = bits == 16 ? ma_format_s16 : bits == 24 ? ma_format_s24 : bits == 32 ? ma_format_s32 : ma_format_unknown;
    if (format == ma_format_unknown || channels == 0 || rate == 0) {
        delete q;
        return nullptr;
    }
    q->capacityFrames = rate * 2u;
    q->startThreshold = rate / 4u;
    if (ma_pcm_rb_init(format, channels, q->capacityFrames, nullptr, nullptr, &q->ring) != MA_SUCCESS) {
        delete q;
        return nullptr;
    }

    if (ma_context_init(nullptr, 0, nullptr, &q->context) == MA_SUCCESS) {
        q->contextInit = true;
    }

    std::string requestedId = (device_id && device_id[0] != '\0') ? std::string(device_id) : std::string("default");
    bool useExplicit = (requestedId != "default");
    ma_device_id selectedId{};
    bool hasSelectedId = false;
    std::string selectedName;
    std::string defaultId = "default";
    std::string defaultName = "System Audio Output";

    if (q->contextInit) {
        ma_device_info* playbackInfos = nullptr;
        ma_uint32 playbackCount = 0;
        if (ma_context_get_devices(&q->context, &playbackInfos, &playbackCount, nullptr, nullptr) == MA_SUCCESS) {
            for (ma_uint32 i = 0; i < playbackCount; ++i) {
                std::string id = encode_device_id(q->context, playbackInfos[i].id);
                if (playbackInfos[i].isDefault) {
                    if (!id.empty()) defaultId = id;
                    if (playbackInfos[i].name[0] != '\0') defaultName = playbackInfos[i].name;
                }
                if (useExplicit && !id.empty() && id == requestedId) {
                    selectedId = playbackInfos[i].id;
                    hasSelectedId = true;
                    selectedName = playbackInfos[i].name;
                }
            }
        }
    }

    int deviceFallback = 0;
    if (useExplicit && !hasSelectedId) {
        // Explicit device is missing or disconnected; safely fall back to system default.
        deviceFallback = 1;
        useExplicit = false;
    }

    auto makeConfig = [&](bool wantExclusive, bool wantExplicit) {
        auto cfg = ma_device_config_init(ma_device_type_playback);
        cfg.playback.format = format;
        cfg.playback.channels = channels;
        cfg.sampleRate = rate;
        cfg.dataCallback = callback;
        cfg.pUserData = q;
        if (wantExplicit && hasSelectedId) {
            cfg.playback.pDeviceID = &selectedId;
        }
        if (wantExclusive) {
            cfg.playback.shareMode = ma_share_mode_exclusive;
            cfg.wasapi.noAutoConvertSRC = MA_TRUE;
        } else {
            cfg.playback.shareMode = ma_share_mode_shared;
        }
        return cfg;
    };

    ma_context* pCtx = q->contextInit ? &q->context : nullptr;
    ma_result initRes = MA_ERROR;
    int actualExclusive = 0;
    const char* exclusiveFallback = "";

    if (exclusive != 0) {
        auto cfg = makeConfig(true, useExplicit);
        initRes = ma_device_init(pCtx, &cfg, &q->device);
        if (initRes == MA_SUCCESS) {
            actualExclusive = 1;
        } else {
            exclusiveFallback = classify_exclusive_fallback(initRes);
            // Automatically fall back to Shared mode on the same device first.
            auto sharedCfg = makeConfig(false, useExplicit);
            initRes = ma_device_init(pCtx, &sharedCfg, &q->device);
        }
    } else {
        auto cfg = makeConfig(false, useExplicit);
        initRes = ma_device_init(pCtx, &cfg, &q->device);
    }

    // If an explicit device still failed to open (e.g. unplugged mid-open), fall back to system default.
    if (initRes != MA_SUCCESS && useExplicit) {
        deviceFallback = 1;
        useExplicit = false;
        if (exclusive != 0) {
            auto cfg = makeConfig(true, false);
            initRes = ma_device_init(pCtx, &cfg, &q->device);
            if (initRes == MA_SUCCESS) {
                actualExclusive = 1;
                exclusiveFallback = "";
            } else {
                exclusiveFallback = classify_exclusive_fallback(initRes);
                auto sharedCfg = makeConfig(false, false);
                initRes = ma_device_init(pCtx, &sharedCfg, &q->device);
            }
        } else {
            auto cfg = makeConfig(false, false);
            initRes = ma_device_init(pCtx, &cfg, &q->device);
        }
    }

    if (initRes != MA_SUCCESS) {
        if (q->contextInit) ma_context_uninit(&q->context);
        ma_pcm_rb_uninit(&q->ring);
        delete q;
        return nullptr;
    }

    ma_device_set_master_volume(&q->device, volume);

    uint32_t actualRate = q->device.playback.internalSampleRate;
    if (actualRate == 0) actualRate = rate;
    uint32_t actualBits = format_bits(q->device.playback.internalFormat);
    if (actualBits == 0) actualBits = bits;
    uint32_t actualChannels = q->device.playback.internalChannels;
    if (actualChannels == 0) actualChannels = channels;

    std::string finalId = useExplicit ? requestedId : defaultId;
    std::string finalName = useExplicit ? selectedName : defaultName;
    if (q->device.playback.name[0] != '\0') {
        finalName = q->device.playback.name;
    }
    if (finalName.empty()) {
        finalName = "System Audio Output";
    }

    std::memset(&q->info, 0, sizeof(q->info));
    copy_cstr(q->info.device_id, sizeof(q->info.device_id), finalId.c_str());
    copy_cstr(q->info.device_name, sizeof(q->info.device_name), finalName.c_str());
    q->info.sample_rate = actualRate;
    q->info.bits = actualBits;
    q->info.channels = actualChannels;
    q->info.exclusive = actualExclusive;
    q->info.device_fallback = deviceFallback;
    copy_cstr(q->info.exclusive_fallback, sizeof(q->info.exclusive_fallback), exclusiveFallback);

    outputRate.store(actualRate);
    if (out_info) {
        *out_info = q->info;
    }
    return q;
}

void pcm_queue_info(void* pointer, pcm_output_info* out_info) {
    if (!pointer || !out_info) return;
    auto q = static_cast<PCMQueue*>(pointer);
    *out_info = q->info;
}

int pcm_queue_write(void* pointer, const void* data, uint32_t bytes) {
    auto q = static_cast<PCMQueue*>(pointer);
    if (bytes % q->frameBytes) return -1;
    auto input = static_cast<const unsigned char*>(data);
    auto start = std::chrono::steady_clock::now();
    while (bytes) {
        if (q->aborted.load()) return -1;
        if (q->paused.load()) {
            ma_sleep(2);
            start = std::chrono::steady_clock::now();
            continue;
        }
        ma_uint32 frames = bytes / q->frameBytes;
        void* output = nullptr;
        ma_result code = ma_pcm_rb_acquire_write(&q->ring, &frames, &output);
        if (code != MA_SUCCESS) return int(code);
        if (!frames) {
            if (std::chrono::steady_clock::now() - start > std::chrono::seconds(5)) return -1;
            ma_sleep(1);
            continue;
        }
        std::memcpy(output, input, size_t(frames) * q->frameBytes);
        ma_pcm_rb_commit_write(&q->ring, frames);
        input += size_t(frames) * q->frameBytes;
        bytes -= frames * q->frameBytes;
        if (!q->started && ma_pcm_rb_available_read(&q->ring) >= q->startThreshold) {
            code = ma_device_start(&q->device);
            if (code != MA_SUCCESS) return int(code);
            q->started = true;
        }
    }
    return 0;
}

int pcm_queue_pause(void* p, int pause) {
    static_cast<PCMQueue*>(p)->paused.store(pause != 0);
    return 0;
}
int pcm_queue_volume(void* p, float volume) {
    return int(ma_device_set_master_volume(&static_cast<PCMQueue*>(p)->device, volume));
}
double pcm_queue_get_volume(void* p) {
    float volume = 0;
    return ma_device_get_master_volume(&static_cast<PCMQueue*>(p)->device, &volume) == MA_SUCCESS ? volume : -1;
}
double pcm_queue_position(void* p) {
    auto q = static_cast<PCMQueue*>(p);
    return double(q->completed.load()) / q->rate;
}
double pcm_queue_hardware_rate() { return outputRate.load(); }
int pcm_queue_start(void* p) {
    auto q = static_cast<PCMQueue*>(p);
    q->inputComplete.store(true);
    if (q->started || q->paused.load()) return 0;
    auto code = ma_device_start(&q->device);
    if (code == MA_SUCCESS) q->started = true;
    return int(code);
}
void pcm_queue_stats(void* p, uint64_t* underruns, uint64_t* queued, uint64_t* capacity) {
    auto q = static_cast<PCMQueue*>(p);
    *underruns = q->underruns.load();
    *queued = ma_pcm_rb_available_read(&q->ring);
    *capacity = q->capacityFrames;
}
void pcm_queue_abort(void* p) { static_cast<PCMQueue*>(p)->aborted.store(true); }
double pcm_queue_close(void* p) {
    if (!p) return 0;
    auto q = static_cast<PCMQueue*>(p);
    if (!q->aborted.load()) q->paused.store(false);
    if (!q->aborted.load() && !q->started && ma_pcm_rb_available_read(&q->ring)) {
        ma_device_start(&q->device);
        q->started = true;
    }
    auto start = std::chrono::steady_clock::now();
    while (!q->aborted.load() && q->started && ma_pcm_rb_available_read(&q->ring) &&
           std::chrono::steady_clock::now() - start < std::chrono::seconds(5)) {
        ma_sleep(1);
    }
    ma_device_uninit(&q->device);
    if (q->contextInit) ma_context_uninit(&q->context);
    double seconds = double(q->completed.load()) / q->rate;
    ma_pcm_rb_uninit(&q->ring);
    delete q;
    return seconds;
}
