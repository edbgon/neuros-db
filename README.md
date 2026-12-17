# neuros-db

Music database builder for the 1st-generation Neuros audio player (hard disk
or flash). The Neuros only plays files listed in its database (`WOID_DB`),
which has to be made on a computer. A replacement for positron and NeurosDBM.

> **Beta.** Tested on Linux with firmware 2.28. Windows and macOS builds are
> untested on hardware. Back up `WOID_DB` before first use.

## Download

Linux, Windows and macOS builds are on the
[Releases](https://github.com/edbgon/neuros-db/releases) page. Run
`neuros-gui`, or `neuros-db` for the command line.

On Linux, *Options → Add to the application menu* adds it to your menu.

## Features

- Build the database from the MP3, Ogg, WMA, WAV and FLAC files on the Neuros
  (FLAC needs the [bobris firmware](#bobris-firmware)).
- Add files or folders from the computer.
- Sync a music folder from the computer. Files already on the Neuros under
  other names are recognised and not copied again.
- Edit title, artist, album and genre. Edits survive rebuilds.
- Delete tracks from the Neuros.
- Find and remove duplicate songs.
- Repair `?` left by old taggers (`Don?t` → `Don't`).
- Albums → Artists menu (firmware 2.14+).
- Song maps for the bobris firmware's *Song Map* screen, made during sync.
- Synced lyrics for its *Lyrics* screen: from `.lrc` files, lyrics tags, and
  optionally LRCLIB.
- Accented letters (å ä ö æ ø é ñ ü ...) on the bobris firmware; plain ASCII
  for other firmware.
- Works with the hard disk on a USB-IDE adapter (see below).

The database is backed up before every write, to
`~/.local/share/neuros-db/backups`. Music files that are deleted or
overwritten can't be restored.

## bobris firmware

[bobris firmware](https://github.com/edbgon/neuros-firmware) is a modified
Neuros firmware (based on 2.23) that adds FLAC playback, fixes WMA, Ogg and
battery problems, and runs faster. neuros-db works with it and with the
official firmware; FLAC files only play with bobris.

**Accented letters.** The Neuros fonts have only ASCII: other letters show
as gaps, so neuros-db writes `Bjork` for `Björk`. bobris 11 and later draw
the Latin-1 letters (ÆØÅ, ÄÖÜ, é, ñ, ç, ß and the rest of Western Europe's),
so for it titles, artists, albums and lyrics keep them, and lists sort the
way the player does: accents ignored (é with e), Æ Ø Å after Z (Norwegian
and Danish order; Ä sorts with Æ, Ö with Ø). The setting follows the
firmware in `version.txt`; *Accented letters* in the GUI options, or
`--accents on|off`, overrides it. Letters outside Latin-1 are still
transliterated (Ελλάδα → Ellada), and file names on the Neuros stay ASCII.

**Song maps.** bobris can show the playing song as a loudness picture and
jump to any spot in it (Now Playing → Right → *Song Map*). The player is too
slow to work these out itself, so a sync decodes each song on the computer
(MP3, Ogg, FLAC, WAV; not WMA) and writes the maps to `songmap.dat` on the
Neuros, about 136 bytes per song. Maps are kept in
`~/.config/neuros-db/songmap-cache.dat` too, so each song is decoded
once (about 0.2 s, on all cores). `--no-songmap` skips this;
`neuros-db songmap <target> ~/Music` makes the maps without syncing.

**Lyrics.** bobris shows synced lyrics as the song plays (Now Playing →
Right → *Lyrics*). A sync gathers them for every song, in this order: an
`.lrc` file next to the song (same name), LRC text in the song's lyrics tag,
and, if you tick *look up missing ones on LRCLIB* (CLI: `--lrclib`), the free
[LRCLIB](https://lrclib.net) database. LRCLIB is sent only artist, title,
album and length; neuros-db asks about 85 songs a minute, as LRCLIB asks
clients to, and keeps every answer in `~/.config/neuros-db/lyrics-cache/`,
so each song is asked once (songs it didn't have are asked again after 30
days). The first run over a big library takes a while; Cancel (or Ctrl-C)
stops it and the next run goes on where it stopped. The lyrics go to
`lyrics.dat` on the Neuros (with accented letters if those are on). `--no-lyrics` skips this;
`neuros-db lyrics <target> ~/Music [--lrclib]` gathers them without
syncing. In the GUI, the Sync dialog has a switch for song maps and for
lyrics, and after *Compare*, *Song maps only* and *Lyrics only* buttons.
The track list marks songs that have lyrics (♪ column; *Only without
lyrics* shows the rest). Select songs and click *🎤 Find lyrics…* to look
just those up on LRCLIB and pick the right version of each; the choice is
kept by later syncs.

## Hard disk on a USB-IDE adapter

The Neuros stores its disk byte-swapped, so a computer can't mount it when
the drive is connected directly. neuros-db reads and writes it anyway:
choose *Hard disk on USB-IDE adapter* in the GUI, or give the CLI the device
(`neuros-db info /dev/sdX`). This needs read/write access to the device
(`disk` group on Linux, administrator on Windows).

## Command line

    neuros-db info     <target>               # device and database summary
    neuros-db scan     <target>               # what a rebuild would write
    neuros-db build    <target> [--dry-run]   # rebuild the database
    neuros-db add      <target> FILES|DIRS    # copy music on
    neuros-db sync     <target> ~/Music [--delete] [--dry-run] [--no-songmap] [--no-lyrics] [--lrclib]
    neuros-db songmap  <target> ~/Music       # song maps only (bobris)
    neuros-db lyrics   <target> ~/Music [--lrclib]   # lyrics only (bobris)
    neuros-db edit     <target> --match X --artist Y
    neuros-db delete   <target> --match X [--yes]
    neuros-db dupes    <target> [--delete] [--dry-run]
    neuros-db fix-text <target> [--dry-run]
    neuros-db verify   <target>
    neuros-db backup   <target> [DIR]
    neuros-db disks                           # disks on a USB-IDE adapter

`<target>` is the mounted Neuros (`/run/media/you/NEUROS`) or a raw disk
(`/dev/sdX`). `neuros-db <command> --help` lists the options.

## Build

Rust 1.88 or newer:

    cargo build --release

## License

MIT. The format work is based on [positron](https://www.xiph.org/positron/)
(BSD, Xiph.org Foundation); see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
