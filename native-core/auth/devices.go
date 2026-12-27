package auth

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"os"
	"path/filepath"
	"runtime"
)

// MachineInfo describes the current computer's local Apple Music authorization identity.
type MachineInfo struct {
	ID         string `json:"id"`
	Name       string `json:"name"`
	DeviceType string `json:"deviceType"`
	Current    bool   `json:"isCurrent"`
}

// CurrentMachine returns deterministic metadata for this computer.
func CurrentMachine(profile string) MachineInfo {
	host, err := os.Hostname()
	if err != nil || host == "" {
		host = "Windows PC"
	}
	sum := sha256.Sum256([]byte(host + "\x00" + filepath.Clean(profile)))
	deviceType := "Windows PC"
	if runtime.GOOS == "darwin" {
		deviceType = "Mac"
	} else if runtime.GOOS == "linux" {
		deviceType = "Linux PC"
	}
	return MachineInfo{
		ID:         hex.EncodeToString(sum[:8]),
		Name:       host,
		DeviceType: deviceType,
		Current:    true,
	}
}

// DeauthorizeCurrent removes this computer's local authorization profile safely.
func DeauthorizeCurrent(profile string) error {
	clean := filepath.Clean(profile)
	if profile == "" || clean == "." || filepath.Dir(clean) == clean {
		return errors.New("invalid")
	}
	return os.RemoveAll(profile)
}
