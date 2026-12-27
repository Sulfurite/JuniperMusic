package audio

import "strings"

// Device describes an active audio playback endpoint without private paths or credentials.
type Device struct {
	ID      string `json:"id"`
	Name    string `json:"name"`
	Default bool   `json:"default"`
	Active  bool   `json:"active"`
}

// OutputConfig selects the desired playback device and sharing mode.
type OutputConfig struct {
	DeviceID  string `json:"deviceId"`
	Exclusive bool   `json:"exclusive"`
}

// Normalize returns a canonical copy where empty device IDs map to "default".
func (c OutputConfig) Normalize() OutputConfig {
	c.DeviceID = strings.TrimSpace(c.DeviceID)
	if c.DeviceID == "" {
		c.DeviceID = "default"
	}
	return c
}

// OutputInfo reports the negotiated playback endpoint and format from the native backend.
type OutputInfo struct {
	DeviceID          string `json:"deviceId"`
	DeviceName        string `json:"deviceName"`
	Mode              string `json:"mode"` // "shared" or "exclusive"
	SampleRate        uint32 `json:"sampleRate"`
	Bits              uint8  `json:"bits"`
	Channels          uint8  `json:"channels"`
	DeviceFallback    bool   `json:"deviceFallback,omitempty"`
	ExclusiveFallback string `json:"exclusiveFallback,omitempty"`
}

// DefaultDevice is always returned first so callers can select system-managed routing.
func DefaultDevice() Device {
	return Device{
		ID:      "default",
		Name:    "System Audio Output",
		Default: true,
		Active:  true,
	}
}
