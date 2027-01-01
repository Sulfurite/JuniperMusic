package player

import (
	"syscall"
	"time"
	"unsafe"
)

// time.Now can quantize two fast Windows calls to the same timestamp.
func init() {
	lib := syscall.NewLazyDLL("kernel32.dll")
	now := lib.NewProc("QueryPerformanceCounter")
	var freq int64
	lib.NewProc("QueryPerformanceFrequency").Call(uintptr(unsafe.Pointer(&freq)))
	if freq > 0 {
		seekClock = func() time.Duration {
			var ticks int64
			now.Call(uintptr(unsafe.Pointer(&ticks)))
			return time.Duration(ticks/freq)*time.Second + time.Duration(ticks%freq)*time.Second/time.Duration(freq)
		}
	}
}
