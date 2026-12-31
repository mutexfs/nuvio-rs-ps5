# Changes

## 0.15.0

- Scrubbing previews: Left or Right in a film opens a row of pictures, ten seconds apart. L1 and R1 go a minute, holding
  glides faster and faster, Cross goes there, Circle cancels. Only the title and the bar are under it. Until the right
  picture is there, the nearest one stands in, a little darker. Film and previews together never use more connections
  than you have set. Not for .ts and .m2ts files.
- "Scrubbing previews" in Settings, Playback, Player Interface: Off, When skipping (the start) or Load ahead. The last one
  collects the pictures while the film plays, so that they are there at once, and downloads 100 MB to 1 GB more per film.
- A Next Episode card near the end of an episode: Cross starts it. An episode that ends now leads on to the next one,
  also with autoplay off.
- The time and "Ends at" are at the top right of the player.
- The controls of the player take less room: one line with the times and the buttons that cannot be guessed. Format labels
  moved to a new Info screen (Options button): source, file, video, sound and subtitles.
- Playback stats, one line at the top left while a video plays: dropped pictures, bitrate, download speed and buffer.
  Pictures skipped to catch up after a jump, a pause or a wait for data are not counted as dropped. Off until you turn it
  on, in Info or in Settings, Playback, Player Interface.
- A place or chapter chosen while paused plays at once.
- Home: every row keeps its own place, as on Android TV. Going right in one no longer moves the others.
- Discover and Library: Right stops at the edge of the grid instead of going on in the next line.
- Settings has the same tabs as Android TV and shows when there are more. Playback is grouped in sections that open and
  close; subtitles and network are now there. Add-ons moved from the menu on the left to Settings, Content & Discovery.
- Sources: L1 and R1 switch the tabs, Triangle opens a list of orders, and the one in use stands above the sources.
- TrueHD: after a jump the sound no longer falls back to stereo. Info says how the sound is sent.
- Cast photos and roles come from the add-on when it has them. Otherwise, of two people with one name, the one with more
  parts is taken, not a singer who happens to be called the same.
- Cast, director and age rating show for add-ons that keep them in Nuvio's own fields, and a length like "2h35min" is no
  longer shown as "2m".
- Add-ons: the box at the top installs one. Before, it was only a picture and the real one was below the list.
- Sharper menus on a 4K TV. The menus are drawn at 1080p and were simply stretched; now edges and letters stay sharp.
  Settings, Advanced, "Sharper menus" turns it off.
- Someone in the cast can be opened: photo, date of birth, a short text, and their films and series, newest first.
  Each part shows as soon as it is there.
- Chapters: Up or Down while a film plays opens the list, when the file has chapters.
- "Restart and update" installs a new version and opens Nuvio RS again. The same after changing the picture output.
  This works from the update after this one on. A message says that it is restarting, and another one asks you to open it
  yourself if the console did not let it open.
- An update can also be installed from Settings, About, "Version". Before, closing the banner on Home left no way to it.
- Discover, Search and Library load the next titles and posters before you get to them.
- Sources in the add-on's own words, with its symbols and flags, so that you see the languages of the sound and the
  subtitles before you open one. The selected source opens to show all of its text. Settings, Layout, "Add-on's own
  source text". Asked for by AwysleyE (#29).
- Auto sync, as on Android TV: subtitles from an add-on take over the timing of the ones inside the video, also when those are
  Blu-ray pictures or in another language. It finds a delay, another film speed and scenes that were cut. The state is at
  the bottom left of the subtitle menu. When it is not sure, nothing changes. Some files do not list their subtitles; there
  it compares while the film plays, which takes a minute or two of talking. Settings, Playback, Subtitles turns it off.
- Subtitles can look as you like, in Settings and with Square while a film plays: position, thickness, font (Nuvio, Serif,
  Mono or your own), text opacity, outline, color and corners of the background, strength and size of the shadow, and a
  brightness of their own for HDR films. "Reset" brings the normal look back.
- Your own font for subtitles: put .ttf or .otf files in a folder named "fonts" on a USB drive and choose one in Settings,
  Playback, Subtitles. The dark background behind subtitles goes from 10% to 100%. Asked for by ibrwo (#20).

By [Andrea17982](https://github.com/Andrea17982):

- The last pictures and the last sound of a film are played, and a film whose sound stops early no longer stands still (#21).
- Even picture timing when the sound goes out in stereo (#22).
- A network outage of up to a minute no longer ends the film; it goes on when the connection is back (#23).
- The controls stay visible while an AV1 film is paused (#24).
- DVDs and other videos with pixels that are not square have the right shape (#25).
- Films with 5.1 or 7.1 sound are up to 7.7 dB louder in stereo, without distortion in loud scenes (#26).
- When the video runs out of data it collects a few seconds before it goes on, instead of stopping again and again (#27).
- Sound with more than 16 bits and the colours of the picture are finer: what does not fit becomes a faint noise instead
  of steps (#1, #2).
- The colours of a video follow its own label instead of its size (#3).
- "4K menus (experimental)" in Settings, Advanced: the graphics chip draws the menus at the resolution of the TV. Off
  unless you turn it on (#4).

## 0.14.9

- The menus are much faster: a page with posters is drawn in about 9 ms instead of 60. Every picture is brought to its
  size once instead of every time.
- Posters and backdrops are kept on the console (up to about 400 MB in /data/nuvio-rs/pictures, the oldest go first), so
  they are there at once the next time. On Home, the next posters load before you get to them.
- Backdrops and title logos from TMDB are asked for at the size they are shown. Some were originals of up to 9 MB.
  Logos that only exist as SVG are shown too.
- Home shows its rows at once: they are kept from the last time and refreshed while you look at them. The add-ons were
  also asked for everything twice at each start.
- Usenet starts sooner. Up to 4 connections stay logged in while the app is open and are let go a few minutes after it is
  closed. All indexers are asked at once, pieces play while they still arrive, and work for a place you jumped away from
  is dropped.
- Usenet: the lists of pieces of the last 30 videos are kept in /data/usenet/nzb, so the same source starts sooner the
  next time.
- TorBox: where a video is gets remembered, so playing it again takes one question instead of three. Only numbers are
  kept, in /data/nuvio-rs/torbox.json.
- Going on with a video opens it at that place. Before, it was opened at the start and then jumped.
- After a jump the nearest picture is shown at once, while the player works its way to the exact place.
- Some 4K films stood still after a jump, or partway through, while the sound went on or waited. The decoder was given old
  settings from the start of the file instead of the film's own.
- When a source does not start, the loading screen says so and which one is tried next, up to four more. This now also
  works when TorBox has no link for one.
- Copies of whole Blu-ray discs rarely play. They are now last in the list and marked.
- The player shows the year of a film instead of "Feature Presentation".
- The menu on the left is shorter: Usenet and USB drive are now in Settings, Integrations.
- Menu size and Player size in Settings, Appearance: Normal, Large and Extra large. Text stays sharp. Signing in,
  profiles and the Usenet page keep their size.
- The player's title, times and track names are as big as on Android TV. They were about half of that.
- Subtitles are as big as on Android TV. They were 17% too small. They also sit as high as there, and the size goes from
  50% to 200%.
- Settings, Playback: "Picture output" is HDR or SDR only, for a TV without HDR. This was the "HDR output" switch.
  "Sources to show" is All, HDR only or SDR only.
- "SDR only" is now for the whole app: the TV leaves HDR in the menus too, after Nuvio is opened again.
- The update banner says in a few words what is new, and the short list is shown while the update downloads.
- After an update, "What's new" is shown once.
- The source list shows the full file name of the selected source.
- Settings, Appearance: the subtitle rows show a line exactly as it looks in a film.
- Signing in shows its three steps.
- Descriptions in Settings use the whole width, so most are no longer cut off.

## 0.14.8

- Nuvio RS can update itself. The banner on Home now has "Update now": it downloads the new version, checks it, and
  installs it when you close the app. It never starts by itself, and login and settings stay. You still install 0.14.8
  by hand; the button works from the version after it.
- Every update is signed. A download that is damaged, older or not from this project is refused, and the version you have
  stays. If a file cannot be replaced, the old ones are put back.
- Usenet: opening many other sources no longer crashes the helper or stops the video that is playing.
- Usenet: an upload with missing pieces is reported before it starts, so the next source can be tried. Before, the picture
  broke or the film ended early.
- Usenet: uploads that list a piece twice play correctly.
- Usenet: a damaged piece in an upload costs a short moment of the picture. Before, the video stopped there every
  time.
- Usenet: indexers on a port of their own work, and so do older RAR uploads with a comment inside.
- Links with a user name and password, with spaces, or that lead on to another address now play. The password is only
  sent to the server it belongs to.
- Pressing a title in Continue Watching goes on where you stopped, with the source used last. If that is gone, the list of
  sources opens. Hold Cross for the page of the title.
- After the newest episode, the next one is no longer started before it is out. Continue Watching shows when it airs.
- Titles from add-ons with their own IDs (anime, for example) keep their place in the library and in Continue Watching.

Most of these were found by [Andrea17982](https://github.com/Andrea17982).

## 0.14.7

- Player: Circle hides the controls, also while paused. Press it again to leave the video.
- What you watch and save on the PS5 now goes to your Nuvio account, so your other Nuvio apps show it too. This was off
  before. Settings, Account, "Sync changes to your account" turns it off.
- When a source does not start, up to two more from the list are tried. Settings can turn it off.
- New setting "Start the last source": Play goes on with the source you used last. Off at first.
- Arabic, Persian and Urdu text: subtitles, titles and add-ons, with joined letters from right to left.
- Keyboards work like the one of the console: Triangle is space, Square deletes (hold it for more), L2 is shift and R2
  starts. The keys show these buttons.
- Music notes in subtitles are drawn, not shown as boxes.
- Player: shows when the video ends, and no longer shows technical text. That is in the log.
- Closing the app no longer switches a TV that runs at 120 Hz to 60 Hz first.
- Refreshing the add-ons without internet no longer removes their catalogs and sources.
- An add-on address with certain letters no longer freezes the app, and a password inside a link stays out of the log.

By [Andrea17982](https://github.com/Andrea17982), who also found the two bugs above:

- Servers that go silent no longer block playback for good.
- Jumping or changing the sound while paused works.
- Pictures are loaded again after a network problem.
- DVDRips are no longer tagged Dolby Vision, and direct links show their quality and size.
- Embedded subtitles show all lines at once, without drawings.
- One damaged title no longer empties the whole source list.
- Broken or hostile servers can no longer crash the helpers with false sizes.

## 0.14.6

- Soft menu sounds for moving, selecting and going back. Settings, Appearance: Off, Soft or Normal. Never during a video.
- A banner like the one in Nuvio TV tells you when a new version is out. Square dismisses it. It asks GitHub once a day;
  Settings, About turns it off.
- Sources: only one source "like last time" goes on top. The rest is sorted by size again, so big ones are not buried.
- Profile pictures are checked for a new version once a day, not once a month.
- Clearer messages when a source does not play.
- Settings, About shows where to report a problem.
- The Usenet helper no longer gives web pages of other programs access.

## 0.14.5

- The app has its own ID, `PPSA98787`, so it no longer clashes with Nuvio PS5. It gets a new tile; login and
  settings stay. The old `PPSA99997` tile and folder can be deleted.

## 0.14.4 (first public release)

- Episodes show how long they are and when they aired.
- Profile pictures are kept on the console, so they are there at once.
- The helpers only answer the PS5 itself, always check certificates, and keep their logs small.
- Usenet: uploads with scrambled names play when they are plain RAR sets; others say why they can't.
- Short descriptions no longer end in dots.
- No home screen music.

## 0.14.3

- Title pages open at once; the details glide and fade in when they arrive.
- Trailers play inside the app and start in about two seconds. Nothing is asked from YouTube before you press the button.
- New home screen picture, launch picture.
- Cast and More Like This tabs, profile pictures, English as the default sound.

## 0.14.0

- Skip intro, recap and credits. Subtitles from add-ons and from files next to a USB film.
- Library, and sharing changes with your Nuvio account (off by default).

## 0.13.0

- Films from a USB drive.

## 0.12.1

- Fixes for starting and closing the app without a network.

## 0.12.0

- Sound for receivers and soundbars: Dolby Digital, DTS, Dolby Digital Plus and TrueHD over HDMI.
- Audio and subtitles screen. Blu-ray and DVD subtitles.

## 0.11.0 and earlier

- Nuvio account, profiles, Continue Watching, TorBox, Usenet, and the player.
