# Other people's work in Nuvio RS

Nuvio RS as a whole is GPL-3.0-or-later. These parts come from others.

## In this repository

| Part | Where | Licence |
|---|---|---|
| [Nuvio TV](https://github.com/NuvioMedia/NuvioTV) | Screens, rules and texts translated from Kotlin to Rust in `src/`; logo and icons in `pkg/assets` and `sce_sys/icon0.png` | GPL-3.0 |
| [EVO Player](https://github.com/sainsaji/EVO-PLAYER-PS5) by sainsaji, a fork of [ProsperoPlayer](https://github.com/KINGDKAK/ProsperoPlayer) | `pkg/evo-ref`: hardware decoding, graphics and shaders. Unchanged, except `evo_agc_runtime.c`, `evo_agc_runtime.h` and `evo_vdec_native.c`, which were changed for Nuvio RS in December 2026. The `video_yuv_*` shaders include the dither from EVO Player pull request #332. Its notice: `pkg/evo-ref/NOTICE` | GPL-3.0 |
| Native app tools, © 2026 BlackBearReloaded | `pkg/evo-ref/native-app`, taken over through EVO Player. Also builds `libc.prx`, a clean-room file with no Sony code | GPL-3.0-or-later |
| Choice between BT.601 and BT.709, from [EVO Player pull request #359](https://github.com/sainsaji/EVO-PLAYER-PS5/pull/359) | `evo_sdr_matrix.h`, `evo_vdec_ffmpeg.c`, `pp_frame.h` and `pp_playback.h` in `pkg/evo-ref` | GPL-3.0 |
| PS5 tile table from SDL, © 1997-2018 Sam Lantinga | `pkg/evo-ref/SDL_ps5tilemap.inc`, `src/ps5_tilemap.rs` | zlib |
| [libwebp](https://chromium.googlesource.com/webm/libwebp), © Google | `pkg/third_party/libwebp` | BSD-3-Clause |
| [stb_image, stb_image_write, stb_truetype](https://github.com/nothings/stb) by Sean Barrett | `pkg/third_party` | MIT or public domain |
| [Inter](https://github.com/rsms/inter), © The Inter Project Authors | `pkg/assets/inter_*` | SIL OFL 1.1, `pkg/assets/OFL.txt` |
| [Noto Emoji](https://github.com/googlefonts/noto-emoji), © Google; its flags come from [region-flags](https://github.com/fonttools/region-flags) | `pkg/assets/emoji.pack`, made smaller by `tools/make_emoji.py` | Apache-2.0; the flags are in the public domain |
| [Noto Sans Arabic](https://github.com/notofonts/arabic), © 2022 The Noto Project Authors | `pkg/assets/arabic_*`, only the letters used | SIL OFL 1.1, `pkg/assets/OFL-NotoSansArabic.txt` |
| [Noto Sans Symbols](https://github.com/notofonts/symbols), © 2022 The Noto Project Authors | `pkg/assets/notes_ttf.h`, only the music signs | SIL OFL 1.1, `pkg/assets/OFL-NotoSansSymbols.txt` |
| Mozilla's list of certificate authorities, from curl.se | `pkg/PPSA98787/assets/cacert.pem`, also built into the two helpers | MPL-2.0 |

## Downloaded while building, and part of the finished app

| Part | Version | Licence |
|---|---|---|
| [FFmpeg](https://ffmpeg.org) | 7.1.1, without GPL or non-free options; settings in `pkg/Dockerfile.audio` | LGPL-2.1-or-later |
| [dav1d](https://code.videolan.org/videolan/dav1d) | 1.5.1 | BSD-2-Clause |
| [Mbed TLS](https://github.com/Mbed-TLS/mbedtls) | 3.6 branch | Apache-2.0 or GPL-2.0-or-later |
| [zlib](https://github.com/madler/zlib) | 1.3.1 | zlib |
| [PS5 payload SDK](https://github.com/ps5-payload-dev/sdk) | current when built | GPL-3.0 |
| Rust `core` and `alloc` | nightly | MIT or Apache-2.0 |

## Data the app shows

Cast photos, the series of an actor and episode lengths come from [TVmaze](https://www.tvmaze.com) (CC BY-SA 4.0).
The texts about actors come from [Wikipedia](https://en.wikipedia.org) (CC BY-SA 4.0).

## Our own

The home screen picture and the launch picture are original. The script that made them is in `art/`. The logo in the launch picture is Nuvio's.

PlayStation and PS5 are trademarks of Sony Interactive Entertainment. This project contains no Sony SDK files.
