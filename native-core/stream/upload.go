package stream

// Uploaded library songs: a plain MP3 or AAC file, downloaded whole and decoded in memory.

import (
	"bytes"
	"context"
	"errors"
	"io"
	"math"
	"net/http"
	"strconv"
	"time"

	"github.com/Eyevinn/mp4ff/mp4"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/hajimehoshi/go-mp3"
)

const maxUpload = 256 << 20

var uploadClient = &http.Client{Timeout: 3 * time.Minute, Transport: mediaTransport()}

// Upload is a downloaded file, ready to decode from start seconds.
type Upload struct {
	data  []byte
	mp3   bool
	start float64
}

// At is the same downloaded file, ready to decode from start seconds. The data is shared and
// only ever read.
func (u *Upload) At(start float64) (*Upload, error) {
	if math.IsNaN(start) || math.IsInf(start, 0) || start < 0 {
		return nil, errors.New("seek outside track")
	}
	return &Upload{u.data, u.mp3, start}, nil
}

// PrepareUpload downloads the file at url. No subscriber token is sent with it.
func PrepareUpload(ctx context.Context, url, extension string, start float64) (*Upload, error) {
	if extension != "mp3" && extension != "m4a" {
		return nil, errors.New("unsupported upload format: " + extension)
	}
	if math.IsNaN(start) || math.IsInf(start, 0) || start < 0 {
		return nil, errors.New("seek outside track")
	}
	request, err := http.NewRequestWithContext(ctx, "GET", url, nil)
	if err != nil {
		return nil, errors.New("invalid media request")
	}
	response, err := uploadClient.Do(request)
	if err != nil {
		return nil, errors.New("media network unavailable")
	}
	defer response.Body.Close()
	if response.StatusCode != 200 {
		return nil, errors.New("upload download failed: HTTP " + strconv.Itoa(response.StatusCode))
	}
	if response.ContentLength > maxUpload {
		return nil, errors.New("upload is too large")
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, maxUpload+1))
	if err != nil {
		return nil, errors.New("media read failed")
	}
	if len(data) == 0 {
		return nil, errors.New("empty upload")
	}
	if len(data) > maxUpload {
		return nil, errors.New("upload is too large")
	}
	return &Upload{data, extension == "mp3", start}, nil
}

// Decode has the callbacks of Prepared.Decode. An unencrypted file needs no keys.
func (u *Upload) Decode(ctx context.Context, _ Keys, onFormat func(codec.Format) error, emit func([]byte) error) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if u.mp3 {
		return u.decodeMP3(ctx, onFormat, emit)
	}
	return u.decodeAAC(ctx, onFormat, emit)
}

func (u *Upload) decodeMP3(ctx context.Context, onFormat func(codec.Format) error, emit func([]byte) error) error {
	decoder, err := mp3.NewDecoder(bytes.NewReader(u.data))
	if err != nil {
		return errors.New("unreadable MP3")
	}
	// The decoder always gives 16-bit stereo.
	rate := decoder.SampleRate()
	// go-mp3 indexes frameStarts without checking a seek against the file length.
	if rate <= 0 || u.start*float64(rate) >= float64(decoder.Length()/4) {
		return errors.New("seek outside track")
	}
	if _, err := decoder.Seek(int64(u.start*float64(rate))*4, io.SeekStart); err != nil {
		return errors.New("seek outside track")
	}
	if err := onFormat(codec.Format{Codec: "mp3", SampleRate: uint32(rate), Channels: 2, Bits: 16}); err != nil {
		return err
	}
	buffer := make([]byte, 16<<10)
	for {
		if err := ctx.Err(); err != nil {
			return err
		}
		n, err := io.ReadFull(decoder, buffer)
		if n -= n % 4; n > 0 {
			if e := emit(buffer[:n]); e != nil {
				return e
			}
		}
		if err == io.EOF || err == io.ErrUnexpectedEOF {
			return nil
		}
		if err != nil {
			return errors.New("unreadable MP3")
		}
	}
}

func (u *Upload) decodeAAC(ctx context.Context, onFormat func(codec.Format) error, emit func([]byte) error) error {
	file, err := mp4.DecodeFile(bytes.NewReader(u.data))
	if err != nil || file.Moov == nil || file.Moov.Trak == nil {
		return errors.New("unreadable M4A")
	}
	trak := file.Moov.Trak
	mdia := trak.Mdia
	if mdia == nil || mdia.Mdhd == nil || mdia.Minf == nil || mdia.Minf.Stbl == nil {
		return errors.New("unreadable M4A")
	}
	table := mdia.Minf.Stbl
	if table.Stsd == nil || table.Stsd.Mp4a == nil || table.Stsz == nil || table.Stsc == nil || table.Stco == nil && table.Co64 == nil {
		return errors.New("unsupported M4A")
	}
	esds := table.Stsd.Mp4a.Esds
	if esds == nil || esds.DecConfigDescriptor == nil || esds.DecConfigDescriptor.DecSpecificInfo == nil {
		return errors.New("AAC configuration missing")
	}
	decoder, err := codec.NewAAC(esds.DecConfigDescriptor.DecSpecificInfo.DecConfig)
	if err != nil {
		return err
	}
	defer decoder.Close()
	format := decoder.Format()
	frame := int(format.Channels) * int(format.Bits/8)
	if frame == 0 || format.SampleRate == 0 || u.start*float64(format.SampleRate) >= float64(math.MaxInt64/int64(frame)) {
		return errors.New("seek outside track")
	}
	if err := onFormat(format); err != nil {
		return err
	}
	skip := int64(u.start*float64(format.SampleRate)) * int64(frame)

	var chunks []uint64
	if table.Stco != nil {
		for _, offset := range table.Stco.ChunkOffset {
			chunks = append(chunks, uint64(offset))
		}
	} else {
		chunks = table.Co64.ChunkOffset
	}
	sample := uint32(1)
	count := table.Stsz.SampleNumber
	if count == 0 || uint64(count) > uint64(len(u.data)) {
		return errors.New("invalid M4A sample count")
	}
	emitted := false
	entry := 0
	for index, offset := range chunks {
		entries := table.Stsc.Entries
		for entry+1 < len(entries) && uint32(index+1) >= entries[entry+1].FirstChunk {
			entry++
		}
		if len(entries) == 0 {
			break
		}
		for i := uint32(0); i < entries[entry].SamplesPerChunk && sample <= count; i++ {
			if err := ctx.Err(); err != nil {
				return err
			}
			size := table.Stsz.SampleUniformSize
			if size == 0 {
				if int(sample) > len(table.Stsz.SampleSize) {
					return errors.New("unreadable M4A")
				}
				size = table.Stsz.SampleSize[sample-1]
			}
			if size == 0 || offset > uint64(len(u.data)) || uint64(size) > uint64(len(u.data))-offset {
				return errors.New("truncated M4A")
			}
			pcm, err := decoder.Decode(u.data[offset : offset+uint64(size)])
			if err != nil {
				return err
			}
			offset += uint64(size)
			sample++
			if skip >= int64(len(pcm)) {
				skip -= int64(len(pcm))
				continue
			}
			pcm, skip = pcm[skip:], 0
			if len(pcm) > 0 {
				emitted = true
				if err := emit(pcm); err != nil {
					return err
				}
			}
		}
	}
	if sample <= count {
		return errors.New("truncated M4A")
	}
	if !emitted {
		return errors.New("seek outside track")
	}
	return nil
}
