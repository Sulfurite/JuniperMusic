package automix

/*
#cgo CXXFLAGS: -std=c++17 -O3 -I${SRCDIR}/../third_party
#cgo windows LDFLAGS: -lstdc++
#cgo linux LDFLAGS: -lstdc++ -lm
#cgo darwin LDFLAGS: -lc++
#include "stretch.h"
*/
import "C"
import "unsafe"

func glide(in []float32, frames, rate, channels int, initial, final float64) []float32 {
	if frames <= 0 || len(in) == 0 || channels < 1 || rate < 8000 {
		return nil
	}
	out := make([]float32, frames*channels)
	if C.am_glide((*C.float)(unsafe.Pointer(&in[0])), C.int(len(in)/channels), (*C.float)(unsafe.Pointer(&out[0])), C.int(frames), C.int(rate), C.int(channels), C.double(initial), C.double(final)) == 0 {
		return nil
	}
	return out
}
