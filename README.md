# AlignLyrics

A self-hosted web app that times lyrics to music, word by word, and plays them.

It separates the vocals of a song, matches each word of the lyrics to the audio and writes
TTML, enhanced LRC or Lyricsfile YAML. It also has a sync editor, a lyrics library, a music
player (TunePlayer), lyrics videos, karaoke, translation, accounts with invites, and lending of
computers between members. Word timing is for English songs, with some support for Romanian.

## Run it

You need [Rust](https://rustup.rs) and [ffmpeg](https://ffmpeg.org) on PATH.
[yt-dlp](https://github.com/yt-dlp/yt-dlp) is needed for YouTube links and music videos.

- Windows: run `start.bat`.
- Linux desktop: run `sh start.sh`.
- Linux server, lent computers and graphics cards: see [LINUX.md](LINUX.md).
- Automated accounts: see [BOTS.md](BOTS.md).

The app opens on port 8317. Both start scripts also open it to your home network.

## Models

The models are not part of this repository. Put them in `Downloads/hubertfa-model`, or pass
`--models <folder>`.

| File | What it does | Source | Licence |
| --- | --- | --- | --- |
| `hubertfa_pt_mm_s12000_line1_bg1_fp32_webgpu_v2.onnx` | Times the words | HubertFA, as used by [Composer](https://github.com/better-lyrics/composer) | CC BY-NC-SA 4.0, **non-commercial only** |
| `hubertfa_v007_cmudict.txt` | English pronunciations | Same as above | Same as above |
| `mel-roformer.fp16.onnx` | Separates the vocals (preferred) | [phuongnse/mel-roformer-kim-onnx](https://huggingface.co/phuongnse/mel-roformer-kim-onnx) | MIT |
| `htdemucs_ft_vocals.onnx` | Separates the vocals (used without the one above) | [StemSplitio/htdemucs-ft-vocals-onnx](https://huggingface.co/StemSplitio/htdemucs-ft-vocals-onnx) | MIT |

## Optional services

- Undertow: put your server's address in `undertow-url.txt` beside `start.bat`, or set
  `UNDERTOW_URL`. The API key is entered in the app.
- Discord status: put your application ID in `discord-app-id.txt` and switch it on in the settings.

## The web page

`web/dist` holds the built page, so running the app needs no Node. After changing `web/src`:

    cd web
    npm ci
    npm run build

## Licence

AlignLyrics is free software under the [GNU Affero General Public License v3.0](LICENSE). If you
change it and let others use your copy over a network, you must offer them your source.

## Credits

- [Composer](https://github.com/better-lyrics/composer) (AGPL-3.0): pronunciation lookup, phone
  sequences and decoder, ported to Rust.
- [BitChord](https://github.com/TeamBitChord/BitChord-PC) (GPL-3.0): the analysis around the beat
  model, ported to Rust (`src/automix.rs`).
- [spotify-canvas-downloader](https://github.com/Delitefully/spotify-canvas-downloader) (GPL-3.0):
  the Canvas request follows it.
- [apple-music-animated-artworks](https://github.com/m8tec/apple-music-animated-artworks): animated covers.
- [Beat This!](https://github.com/CPJKU/beat_this) (MIT): the beat model.
- [am-lyrics](https://github.com/binimum/am-lyrics) (MPL-2.0) and
  [braccato](https://github.com/better-lyrics/braccato) (MIT): lyrics rendering.
- [LDNOOBW word lists](https://github.com/LDNOOBW/List-of-Dirty-Naughty-Obscene-and-Otherwise-Bad-Words)
  (CC BY 4.0), trimmed.
- Google Sans Flex (OFL 1.1), Material Symbols and material-color-utilities (Apache-2.0).
- The Android robot is reproduced or modified from work created and shared by Google and used
  according to terms described in the Creative Commons 3.0 Attribution License.

Lyrics and music are not part of this project and belong to their owners.
