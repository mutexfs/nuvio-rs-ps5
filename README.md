<div align="center">

<img src="docs/images/launch.jpg" alt="Nuvio RS" width="720">

# Nuvio RS for PS5

An unofficial port of the [Nuvio TV](https://github.com/NuvioMedia/NuvioTV) Android TV app
to jailbroken PlayStation 5 consoles. A real PS5 app in Rust and C, with 4K HDR on the
hardware decoder. No browser inside.

</div>

> [!IMPORTANT]
> This is a fan project. It is **not made by, supported by or connected to Nuvio or Sony**.
> Please don't ask the Nuvio team for help with it; use this project's Issues instead.
>
> It is a media player and comes with no films, series or streams. What you see depends on the
> add-ons and services you connect yourself.

<table>
<tr><td><img src="docs/images/ps5-home.jpg" alt="Home"></td><td><img src="docs/images/ps5-title.jpg" alt="Title page"></td></tr>
<tr><td><img src="docs/images/ps5-episodes.jpg" alt="Episodes and cast"></td><td><img src="docs/images/ps5-series.jpg" alt="Series"></td></tr>
</table>

*Screenshots from a real PS5. Posters and pictures belong to their owners and are not part of this project.*

**Made with AI:** this port was written with Claude, by someone who wanted Nuvio on a PS5. The code is all here, so
have a look before you trust it.

## What it does

- **Looks and works like Nuvio on a TV**: Home, Discover, Search, Library, title pages, cast,
  episodes, profiles with PIN.
- **Your Nuvio account**: sign in with a QR code. Add-ons, library and Continue Watching come along.
  What you watch and save on the PS5 goes back to your account. Settings, Account turns that off.
- **Stremio add-ons**, **TorBox**, and **Usenet** with your own provider.
- **Films from a USB drive** (exFAT or FAT32), including subtitle files next to the film.
- **Video**: H.264, HEVC and VP9 up to 4K, AV1 in software, HDR10. Dolby Vision files play as HDR10
  or SDR, because the PS5 can't send Dolby Vision.
- **Sound**: stereo, Dolby Digital 5.1, 7.1 PCM, or untouched Dolby Digital, Dolby Digital Plus and TrueHD
  (with Atmos) for a receiver.
- **Subtitles**: text, Blu-ray and DVD pictures, and add-ons, with your own font, size, colour and background.
- **Updates itself**: a banner tells you when a new version is out, and one button installs it.
- **Info while you watch**: Options shows the source, file, video and sound, and can turn on a line with dropped
  pictures, bitrate, download speed and buffer.
- **Extras**: scrubbing previews, chapters, trailers inside the app, skip intro, next
  episode, what else an actor is in, and the source and tracks you picked last time.

## What you need

| | |
|---|---|
| Console | A jailbroken PS5 with working **kstuff** |
| Home screen | [**ShadowMountPlus**](https://github.com/drakmor/ShadowMountPlus) or something else that adds apps from `/data/homebrew` |
| Payloads | An **ELF loader** on port 9021 |
| Copying files | An **FTP server** on the PS5 |

**Firmware:** tested on **14.23**, and two people reported that it works on 14.42. Other firmware may work if the tools
above do. Please report how it goes. Don't update your PS5 for this app.

## Install

1. Download the zip from [Releases](../../releases) and unpack it.
2. Copy the whole `PPSA98787` folder to `/data/homebrew/` on the PS5 by FTP.
   You should end up with `/data/homebrew/PPSA98787/eboot.bin`.
3. Let ShadowMountPlus scan. **Nuvio RS** appears on the home screen.
4. After every PS5 restart, run your jailbreak, kstuff and ELF loader before opening it.

**Updating:** from 0.14.8 on, press "Update now" in the banner on Home. 0.15.0 and later have a "Restart and update" button
for the rest; in 0.14.8 and 0.14.9, close the app and wait 5 seconds. From an
older version, close Nuvio and copy the new `PPSA98787` folder over the old one. Login and settings stay.

**Coming from 0.14.4?** The app now has its own ID (`PPSA98787`), so it gets a new tile. When it works, delete
the old tile and `/data/homebrew/PPSA99997`. Your login and settings stay.

The app starts its own helpers. [`docs/SETUP.txt`](docs/SETUP.txt) has the full guide: sound settings, USB,
Usenet and updating.

With Python on your PC, `tools/install.py` does steps 2 and 3, and updates too:

```
python tools/install.py 192.168.1.50         # shows what would change
python tools/install.py 192.168.1.50 --go    # does it
```

## Controls

| Button | |
|---|---|
| Cross | Open, play, pause |
| Circle | Back. On Home it opens the menu; from there, Circle twice closes the app |
| L1 / R1 | Switch tabs |
| Triangle (in the list of sources) | Choose the order |
| Square (while playing) | Audio and subtitles |
| Left / Right (while playing) | Look for a place with pictures, then Cross. L1 / R1: a minute |
| Up / Down (while playing) | Chapters |
| Options (while playing) | Info about the video, and the playback stats |
| On a keyboard | Triangle: space, Square: delete, L2: shift, R2: go |
| Circle (while playing) | Hides the controls; again leaves the video |

## Good to know

- **Your logins stay on the PS5**, in `/data/nuvio-rs` and `/data/usenet`. The app has no tracking.
  When you report a problem, send only `/data/nuvio-rs/nuvio-rs.log`, never the other files.
- **The two helpers only answer the PS5 itself.** Other devices in your network can't use them, and they refuse servers
  whose certificate isn't valid.
- **What it contacts by itself:** Nuvio (once you sign in), Cinemeta, TVmaze (cast photos and episode lengths), your add-ons, and
  GitHub once a day for the newest version number (Settings, About turns that off).
  Wikipedia only when you open someone from the cast. YouTube and Google's DNS only when you press Trailer.
- **Known problems:** Hebrew, Chinese, Japanese, Korean and some other scripts show as boxes. DTS-HD MA is sent as 7.1 PCM.

## Build it yourself

You need Docker and Python:

```
python build.py all
```

See [`docs/BUILDING.md`](docs/BUILDING.md) for the details and the source map.

## Thanks

Nuvio RS stands on other people's work:

- [**Nuvio TV**](https://github.com/NuvioMedia/NuvioTV): the app this is translated from, including its icons and logo
- Based on [**EVO Player** by sainsaji](https://github.com/sainsaji/EVO-PLAYER-PS5) for video decoding and graphics on the PS5,
  itself a fork of [ProsperoPlayer](https://github.com/KINGDKAK/ProsperoPlayer)
- **BlackBearReloaded**: the native app tools
- [**ps5-payload-dev**](https://github.com/ps5-payload-dev/sdk): the PS5 SDK
- [**nuvio-pro-ps5**](https://github.com/speed-y/nuvio-pro-ps5): the earlier Nuvio for PS5
- [TVmaze](https://www.tvmaze.com): cast photos, their series and episode lengths (CC BY-SA)
- [Wikipedia](https://en.wikipedia.org): the texts about actors (CC BY-SA)
- FFmpeg, dav1d, Mbed TLS, libwebp, stb, zlib, and the fonts Inter and Noto

The full list with licences is in [`THIRD_PARTY.md`](THIRD_PARTY.md).

## Licence

[GPL-3.0-or-later](LICENSE). If you share a changed version, share its source too.
"Nuvio" and its logo belong to their owners.
