module github.com/InkCitrus/apple-music-native-core

go 1.26

require (
	github.com/Eyevinn/mp4ff v0.50.0
	github.com/hajimehoshi/go-mp3 v0.3.4
)

replace github.com/hajimehoshi/go-mp3 => ./third_party/go-mp3
