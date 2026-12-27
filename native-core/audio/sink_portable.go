//go:build linux || windows

package audio

/*
#cgo CXXFLAGS: -std=c++17 -O2
#cgo linux LDFLAGS: -ldl -lpthread -lm -lstdc++
#cgo windows LDFLAGS: -lole32 -luuid -lwinmm -lstdc++
#include <stdlib.h>
#include "queue.h"
*/
import "C"
import (
	"errors"
	"fmt"
	"strings"
	"unsafe"
)

type Sink struct {
	ptr  unsafe.Pointer
	info OutputInfo
}

func convertOutputInfo(cinfo C.pcm_output_info) OutputInfo {
	mode := "shared"
	if cinfo.exclusive != 0 {
		mode = "exclusive"
	}
	return OutputInfo{
		DeviceID:          C.GoString(&cinfo.device_id[0]),
		DeviceName:        C.GoString(&cinfo.device_name[0]),
		Mode:              mode,
		SampleRate:        uint32(cinfo.sample_rate),
		Bits:              uint8(cinfo.bits),
		Channels:          uint8(cinfo.channels),
		DeviceFallback:    cinfo.device_fallback != 0,
		ExclusiveFallback: C.GoString(&cinfo.exclusive_fallback[0]),
	}
}

func New(rate uint32, channels, bits uint8, volume float32) (*Sink, error) {
	return NewWithConfig(rate, channels, bits, volume, OutputConfig{DeviceID: "default"})
}

func NewWithConfig(rate uint32, channels, bits uint8, volume float32, cfg OutputConfig) (*Sink, error) {
	cfg = cfg.Normalize()
	cID := C.CString(cfg.DeviceID)
	defer C.free(unsafe.Pointer(cID))
	excl := C.int(0)
	if cfg.Exclusive {
		excl = 1
	}
	var cinfo C.pcm_output_info
	p := C.pcm_queue_new_ex(C.uint32_t(rate), C.uint32_t(channels), C.uint32_t(bits), C.float(volume), cID, excl, &cinfo)
	if p == nil {
		return nil, errors.New("native PCM device unavailable")
	}
	return &Sink{ptr: p, info: convertOutputInfo(cinfo)}, nil
}

// Devices returns active playback endpoints with "default" always listed first.
func Devices() []Device {
	const maxDevices = 64
	var raw [maxDevices]C.pcm_device_info
	n := int(C.pcm_list_devices(&raw[0], maxDevices))
	devices := make([]Device, 0, n+1)
	devices = append(devices, DefaultDevice())
	seen := map[string]struct{}{"default": {}}
	for i := 0; i < n; i++ {
		id := strings.TrimSpace(C.GoString(&raw[i].id[0]))
		if id == "" {
			continue
		}
		if _, dup := seen[id]; dup {
			continue
		}
		seen[id] = struct{}{}
		name := strings.TrimSpace(C.GoString(&raw[i].name[0]))
		if name == "" {
			name = id
		}
		devices = append(devices, Device{
			ID:      id,
			Name:    name,
			Default: raw[i].is_default != 0,
			Active:  raw[i].active != 0,
		})
	}
	return devices
}

func (s *Sink) Info() OutputInfo {
	if s == nil {
		return OutputInfo{}
	}
	if s.ptr != nil {
		var cinfo C.pcm_output_info
		C.pcm_queue_info(s.ptr, &cinfo)
		s.info = convertOutputInfo(cinfo)
	}
	return s.info
}

func (s *Sink) Write(data []byte) error {
	if len(data) == 0 {
		return nil
	}
	if r := C.pcm_queue_write(s.ptr, unsafe.Pointer(&data[0]), C.uint32_t(len(data))); r != 0 {
		return fmt.Errorf("PCM output failed (%d)", int(r))
	}
	return nil
}
func (s *Sink) Pause(pause bool) error {
	p := 0
	if pause {
		p = 1
	}
	if r := C.pcm_queue_pause(s.ptr, C.int(p)); r != 0 {
		return fmt.Errorf("PCM pause/resume failed (%d)", int(r))
	}
	return nil
}
func (s *Sink) Volume(volume float32) error {
	if r := C.pcm_queue_volume(s.ptr, C.float(volume)); r != 0 {
		return fmt.Errorf("PCM volume failed (%d)", int(r))
	}
	return nil
}
func (s *Sink) Position() float64      { return float64(C.pcm_queue_position(s.ptr)) }
func (s *Sink) CurrentVolume() float64 { return float64(C.pcm_queue_get_volume(s.ptr)) }
func (s *Sink) Stats() Stats {
	var underruns, queued, capacity C.uint64_t
	C.pcm_queue_stats(s.ptr, &underruns, &queued, &capacity)
	return Stats{uint64(underruns), uint64(queued), uint64(capacity)}
}
func (s *Sink) Start() error {
	if C.pcm_queue_start(s.ptr) != 0 {
		return errors.New("audio start failed")
	}
	return nil
}
func (s *Sink) Abort() { C.pcm_queue_abort(s.ptr) }
func (s *Sink) Close() float64 {
	if s.ptr != nil {
		seconds := float64(C.pcm_queue_close(s.ptr))
		s.ptr = nil
		return seconds
	}
	return 0
}
func HardwareRate() float64 { return float64(C.pcm_queue_hardware_rate()) }
