"""Blind pairs from TestPreparedAutoMix. No network or player profile."""
from array import array
from pathlib import Path
from random import Random
import math
import sys
import wave


def samples(path):
    data = array("h", path.read_bytes())
    if sys.byteorder != "little":
        data.byteswap()
    return data


def write(path, data, gain):
    pcm = array("h", (round(value * gain) for value in data))
    if sys.byteorder != "little":
        pcm.byteswap()
    with wave.open(str(path), "wb") as file:
        file.setparams((2, 2, 44100, 0, "NONE", ""))
        file.writeframes(pcm.tobytes())


def main(old, new, dest):
    dest.mkdir(exist_ok=True, parents=True)
    keys = []
    rng = Random(86031)
    for src in sorted(old.glob("*.s16")):
        pair = [samples(folder / src.name) for folder in (old, new)]
        # Synthetic stereo channels are identical. Active RMS avoids a
        # loudness bias from unequal silent heads/tails. Preserve peak margin.
        levels = []
        for pcm in pair:
            active = [v for v in pcm[::2] if abs(v) > 8]
            levels.append(math.sqrt(sum(v*v for v in active) / max(1, len(active))))
        if not min(levels):
            continue
        target = min(2600, *(level * 30000 / max(map(abs, pcm))
                            for level, pcm in zip(levels, pair)))
        swap = rng.randrange(2)
        keys.append(src.stem + "\t" + "AB"[swap])
        for i, data in enumerate(pair):
            write(dest / (src.stem + "-" + "AB"[i ^ swap] + ".wav"), data, target / levels[i])
    (dest.parent / "reference-key.tsv").write_text("pair\tbaseline\n" + "\n".join(keys))
    (dest / "ratings.tsv").write_text("pair\twords\trhythm\tbass\tnaturalness\tcomments\n" +
        "".join(p.stem + "\t\t\t\t\t\n" for p in sorted(dest.glob("*.wav"))))


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
