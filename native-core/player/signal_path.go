package player

import (
	"fmt"
	"math"

	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/codec"
)

// SignalSource describes the decoded input stream before DSP and output routing.
type SignalSource struct {
	Codec      string `json:"codec"`
	SampleRate uint32 `json:"sampleRate"`
	Bits       uint8  `json:"bits"`
	Channels   uint8  `json:"channels"`
	Quality    string `json:"quality,omitempty"`
}

// DSPStage describes one active processing step in the audio pipeline.
type DSPStage struct {
	Kind   string `json:"kind"`
	Name   string `json:"name"`
	Detail string `json:"detail,omitempty"`
}

// SignalOutput describes the negotiated hardware/OS output endpoint.
type SignalOutput struct {
	Mode              string `json:"mode"`
	DeviceID          string `json:"deviceId"`
	DeviceName        string `json:"deviceName"`
	SampleRate        uint32 `json:"sampleRate"`
	Bits              uint8  `json:"bits"`
	Channels          uint8  `json:"channels"`
	DeviceFallback    bool   `json:"deviceFallback,omitempty"`
	ExclusiveFallback string `json:"exclusiveFallback,omitempty"`
}

// SignalPath describes the real source -> DSP -> output chain for active playback.
type SignalPath struct {
	Source     SignalSource `json:"source"`
	DSP        []DSPStage   `json:"dsp,omitempty"`
	Output     SignalOutput `json:"output"`
	BitPerfect bool         `json:"bitPerfect"`
}

func sourceQuality(f codec.Format) string {
	switch f.Codec {
	case "alac":
		if f.SampleRate > 48000 {
			return "hires"
		}
		return "lossless"
	case "aac":
		return "aac"
	case "mp3":
		return "mp3"
	default:
		return ""
	}
}

// BuildSignalPath constructs the signal path snapshot for a playing/paused/ended track.
func BuildSignalPath(format *codec.Format, info *audio.OutputInfo, outputRate float64, live bool, targetLUFS int32, extraDSP ...DSPStage) *SignalPath {
	if format == nil {
		return nil
	}
	src := SignalSource{
		Codec:      format.Codec,
		SampleRate: format.SampleRate,
		Bits:       format.Bits,
		Channels:   format.Channels,
		Quality:    sourceQuality(*format),
	}

	var dsp []DSPStage
	if !live && targetLUFS != 0 {
		dsp = append(dsp, DSPStage{
			Kind:   "normalization",
			Name:   "LUFS Normalization",
			Detail: fmt.Sprintf("%d LUFS", targetLUFS),
		})
	}
	for _, stage := range extraDSP {
		if stage.Kind != "" {
			dsp = append(dsp, stage)
		}
	}

	out := SignalOutput{
		Mode:       "shared",
		DeviceID:   "default",
		DeviceName: "System Audio Output",
	}
	if outputRate > 0 && !math.IsNaN(outputRate) && !math.IsInf(outputRate, 0) {
		out.SampleRate = uint32(math.Round(outputRate))
	}
	if info != nil {
		if info.Mode != "" {
			out.Mode = info.Mode
		}
		if info.DeviceID != "" {
			out.DeviceID = info.DeviceID
		}
		if info.DeviceName != "" {
			out.DeviceName = info.DeviceName
		}
		if info.SampleRate > 0 {
			out.SampleRate = info.SampleRate
		}
		if info.Bits > 0 {
			out.Bits = info.Bits
		}
		if info.Channels > 0 {
			out.Channels = info.Channels
		}
		out.DeviceFallback = info.DeviceFallback
		out.ExclusiveFallback = info.ExclusiveFallback
	}

	isLossless := src.Codec == "alac"
	isExclusive := out.Mode == "exclusive"
	rateMatches := out.SampleRate > 0 && out.SampleRate == src.SampleRate
	confirmed := info != nil && info.SampleRate > 0 && info.Bits > 0 && info.Channels > 0 &&
		info.Channels == src.Channels && !info.DeviceFallback && info.ExclusiveFallback == ""
	bitsPreserved := src.Bits > 0 && out.Bits >= src.Bits
	noAlteringDSP := len(dsp) == 0 || len(dsp) == 1 && dsp[0].Kind == "gapless"

	return &SignalPath{
		Source:     src,
		DSP:        dsp,
		Output:     out,
		BitPerfect: confirmed && !live && isLossless && isExclusive && rateMatches && bitsPreserved && noAlteringDSP,
	}
}
