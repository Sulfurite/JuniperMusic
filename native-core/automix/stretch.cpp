#include "stretch.h"
#include "signalsmith-stretch/signalsmith-stretch.h"

// Input and output are interleaved. Keep a single phase state across the
// glide. Prime the analysis and synthesis windows before emitting frame 0.
extern "C" int am_glide(const float *src, int frames, float *dst, int target,
                        int rate, int channels, double initial, double final) {
    try {
        signalsmith::stretch::SignalsmithStretch<float> fx(0);
        fx.presetDefault(channels, float(rate));
        const int lead = fx.outputSeekLength(initial);
        if (frames < lead || target < rate/2) return 0;
        const int step = rate/100;
        std::vector<std::vector<float>> in(channels, std::vector<float>(lead+step*2));
        std::vector<std::vector<float>> out(channels, std::vector<float>(step));
        auto fill = [&](int pos, int n) {
            for (int c=0; c<channels; ++c)
                for (int i=0; i<n; ++i)
                    in[c][i] = src[std::min(pos+i, frames-1)*channels+c];
        };
        fill(0, lead);
        fx.outputSeek(in, lead);
        int prev = lead;
        for (int pos=0; pos<target; pos+=step) {
            int n = std::min(target-pos, step);
            double t = double(pos+n)/target;
            // Integral of a linear playback-speed ramp, normalized so the
            // last beat lands exactly at the requested input position.
            int end = lead + int(std::round(frames*t*(2*initial+(final-initial)*t)/(initial+final)));
            if (end-prev > int(in[0].size()) || end < prev) return 0;
            fill(prev, end-prev);
            fx.process(in, end-prev, out, n);
            for (int i=0; i<n; ++i)
                for (int c=0; c<channels; ++c)
                    dst[(pos+i)*channels+c] = out[c][i];
            prev = end;
        }
        return 1;
    } catch (...) { return 0; }
}
