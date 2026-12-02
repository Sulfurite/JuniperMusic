# Adapted desktop extensions

- **Spicetify Themes**, revision `176fdc7b334c3579475edc3f17452bf87f53d51b`. The original Dribbblish, Sleek and SharkBlue `color.ini` files are bundled. Juniper maps their color tokens to its own UI. [Source](https://github.com/spicetify/spicetify-themes/tree/176fdc7b334c3579475edc3f17452bf87f53d51b)
- **Black Cosmic Sky**, revision `3d11d5281f67a3bac7a4453a2a18967ab8e6f351`. The original starfield renderer was adapted in `src/desktop/cosmic-sky.js`. [Source](https://github.com/nlovx/spicetify-cosmic/blob/3d11d5281f67a3bac7a4453a2a18967ab8e6f351/cosmic-sky.js)
- **Spicy Lyrics**, revision `8ee3121b60203beed4481e36e3dc34d995d66276`. The text mask and glow are adapted in `src/desktop/spicy-lyrics.css`. The syllable state and gradient sweep from `LyricsSetter.ts` and `LyricsAnimator.ts` are adapted in `src/desktop/lyrics-timing.js`. These adaptations carry AGPL-3.0. [Source](https://github.com/GamerNation12/spicetify-extensions/tree/8ee3121b60203beed4481e36e3dc34d995d66276/spicy-lyrics)
- **Beautiful Release Date**, revision `8ee3121b60203beed4481e36e3dc34d995d66276`. The release age calculation and floating label were adapted for the native player. [Source](https://github.com/GamerNation12/spicetify-extensions/tree/8ee3121b60203beed4481e36e3dc34d995d66276/beautiful-release-date)

The upstream licenses are included in each directory. The Juniper Beautiful Lyrics preset is an independent renderer inspired by the public project.
