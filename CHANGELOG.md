# Changelog

## [Unreleased]

- LRCLIB lookups that fail (server errors, timeouts) are remembered and the
  song is asked again only after a week, not on every sync; a query LRCLIB
  rejects counts as "not found" (asked again after 30 days). A run that
  stops because LRCLIB or the network is down marks nothing. The same for
  cover lookups.

- Album covers for the bobris firmware's Cover screen (Now Playing > Right >
  Cover): a sync takes each song's cover from the picture in its tags, else
  an image in its folder (cover.jpg, folder.jpg, ...), and with *look up
  missing ones on the Cover Art Archive* (CLI `--cover-lookup`) from
  MusicBrainz / the Cover Art Archive (one album a second, each asked once,
  answers cached). Turned into 112 x 112 black and white and written to
  `artwork.dat`; an album's songs share one picture (about 1.5 KB). CLI:
  `neuros-db covers`, `sync --no-covers`. GUI: a switch in the Sync dialog,
  a *Covers only* button, and the edit panel shows the selected track's
  cover as the player draws it.

## [0.1.0-beta.6] - 2026-12-17

- Accented letters for the bobris firmware (2.29-bobris11 and later):
  titles, artists, albums and lyrics keep the Latin-1 letters (ÆØÅ, ÄÖÜ,
  é, ñ, ç, ß, ...) instead of being turned into ASCII. Lists sort the way
  the player does: accents ignored, Æ Ø Å after Z. On by itself for that
  firmware; *Accented letters* in the GUI options or `--accents
  auto|on|off` overrides it. Other letters are still transliterated, and
  file names on the Neuros stay ASCII. Sync again after updating the
  firmware.
- List order now follows the player's sort table for punctuation too.
- `--artist-albums` help showed the byte-order texts; fixed.
## [0.1.0-beta.5] - 2026-12-16

- Synced lyrics for the bobris firmware's Lyrics screen: a sync gathers
  them from `.lrc` files next to the songs and from lyrics tags, and with
  *look up missing ones on LRCLIB* (CLI `--lrclib`) from lrclib.net (paced,
  each song asked once, answers cached). Written to `lyrics.dat`. CLI:
  `--no-lyrics`, and `neuros-db lyrics` to gather them without syncing.
- The Sync dialog has switches for song maps and lyrics, and *Song maps
  only* / *Lyrics only* buttons to make them without copying anything.
  Cancel during a sync now stops the lyrics step (what was found is kept).
- The track list shows which songs have lyrics (♪), with an *Only without
  lyrics* filter. *🎤 Find lyrics…* looks the selected songs up on LRCLIB and
  lets you pick the right lyrics for each; picks are kept by later syncs.
  LRCLIB's own match for the song comes first (✓), then search results
  ranked by title, artist and length, so title tracks don't pick another
  song of the album.
- LRCLIB hiccups (dropped connections, timeouts) are retried; a song that
  still fails is skipped and asked again next run, and lyrics found so far
  are always kept.

## [0.1.0-beta.4] - 2026-12-16

- FLAC files are indexed (tags from Vorbis comments). Only the bobris
  firmware plays FLAC; files it can't play (over 48 kHz, more than 2
  channels, non-subset block sizes) get a warning.
- WMA and WAV files are indexed too (the Neuros firmware plays both). WMA
  tags and length are read from the ASF header.
- Warnings for files the Neuros can't play: copy-protected WMA, WMA Pro /
  Lossless / Voice, WMA made by ffmpeg (the player's decoder needs the
  superframe layout Microsoft's encoder writes), and WAV that isn't 8/16-bit PCM or has a tag chunk
  (`LIST`, `id3 `) before the audio.
- Copying to the Neuros (Add files, Sync) shows the transfer speed and
  time left, in the GUI progress bar and on the CLI.
- Song maps for the bobris firmware's Song Map screen: a sync decodes each
  song once (MP3, Ogg, FLAC, WAV) and writes `songmap.dat`. CLI:
  `--no-songmap`, and `neuros-db songmap` to make them without syncing.

## [0.1.0-beta.3] - 2026-11-26

- Delete tracks from the Neuros: select them, then *🗑 Delete from Neuros…*
  or the Delete key. CLI: `neuros-db delete --match X --yes`.
- Clicking a track's text now selects the row.
- Sync no longer copies a file over one of another type with the same tags
  (e.g. an MP3 converted from an Ogg replacing the old `.ogg` in place).

## [0.1.0-beta.2] - 2026-11-26

- The window opens right away; the device and its database are read in the
  background with a progress indicator (slow over the Neuros's USB 1.1).
- Tidier main window: fixed toolbar, settings moved to an Options window,
  status bar.
- App icon, also on Wayland: on Linux the icon and a hidden `.desktop` entry
  are installed for the user at startup. *Options → Add to the application
  menu* adds it to the menu.

## [0.1.0-beta.1] - 2026-11-25

First public beta. Tested on Linux with firmware 2.28, over the Neuros's own
USB and with the hard disk on a USB-IDE adapter. Windows and macOS builds are
untested on hardware. Back up `WOID_DB` before first use.

- Build the database from the MP3 and Ogg files on the Neuros.
- Add files or folders; sync a music folder from the computer.
- Edit title, artist, album and genre.
- Find and remove duplicate songs.
- Repair `?` left by old taggers.
- Albums → Artists menu (firmware 2.14+).
- Hard disk on a USB-IDE adapter (byte-swapped) supported.

Not yet: playlists.
