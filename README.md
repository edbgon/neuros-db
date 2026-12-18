# neuros-db

Builds the music database for the first-generation Neuros audio player
(hard disk or flash). The Neuros only plays songs listed in its database,
and that database has to be made on a computer. neuros-db replaces
positron and NeurosDBM.

> **Beta.** Tested on Linux with firmware 2.28. The Windows and macOS builds
> haven't been tried with a player yet. Back up `WOID_DB` before first use.

## Download

Get the Linux, Windows or macOS build from the
[Releases](https://github.com/edbgon/neuros-db/releases) page. Run
`neuros-gui` for the app, or `neuros-db` for the command line.

On Linux, *Options → Add to the application menu* adds it to your menu.

## Features

- Builds the database from the MP3, Ogg, WMA, WAV and FLAC files on the
  Neuros. FLAC needs the [bobris firmware](#bobris-firmware).
- Syncs a music folder from your computer. Songs already on the Neuros
  under other names aren't copied again.
- Adds single files or folders.
- Edits title, artist, album and genre; edits are kept when the database
  is rebuilt.
- Deletes songs, and finds and removes duplicates.
- Repairs the `?` that old taggers left in place of apostrophes
  (`Don?t` → `Don't`).
- Albums → Artists menu (firmware 2.14 and later).
- Works with the hard disk connected through a USB-IDE adapter (see below).

The database is backed up before every change, to
`~/.local/share/neuros-db/backups`. Music files you delete or overwrite
can't be restored.

## bobris firmware

[bobris](https://github.com/edbgon/neuros-firmware) is a reworked Neuros
firmware that adds FLAC, new screens and more. neuros-db works with both
bobris and the official firmware. For bobris, a sync also prepares:

- **Song maps**: the loudness graph on the *Song Map* screen.
- **Lyrics**: synced lyrics for the *Lyrics* screen. They come from an
  `.lrc` file next to the song, the song's lyrics tag, or, if you turn it
  on, the free online [LRCLIB](https://lrclib.net) database.
- **Album covers**: for the *Cover* screen. They come from the picture in
  the song's tags, an image in its folder (`cover.jpg`, `folder.jpg`…), or,
  if you turn it on, the online [Cover Art Archive](https://coverartarchive.org).
- **Accented letters**: å ø æ ä ö é ñ ü and the rest of Western European
  letters are kept, and lists sort the way the player does. With other
  firmware they're turned into plain letters (`Björk` → `Bjork`).

You turn these on and off in the Sync dialog or with command-line options.
The *… only* buttons make them for the songs already on the Neuros, without
copying anything.

**Online lookups** send only the artist, album, title and length of a song.
Answers are saved on your computer, so each song or album is asked about
once. The first run on a big library can take a while; you can cancel it,
and the next run picks up where it stopped.

To choose lyrics by hand, select songs in the track list and click
*🎤 Find lyrics…*. Selecting a single song shows its cover as the player
will draw it.

## Hard disk on a USB-IDE adapter

The Neuros stores its disk in a byte order computers can't read directly,
so the disk won't mount when connected through an adapter. neuros-db can
still read and write it: choose *Hard disk on USB-IDE adapter* in the app,
or give the command line the device (`neuros-db info /dev/sdX`). You need
read/write access to the device: the `disk` group on Linux, administrator
on Windows.

## Command line

    neuros-db info     <target>              # device and database summary
    neuros-db build    <target>              # rebuild the database
    neuros-db sync     <target> ~/Music      # make the Neuros match a folder
    neuros-db add      <target> FILES|DIRS   # copy music on
    neuros-db edit     <target> --match X --artist Y
    neuros-db delete   <target> --match X
    neuros-db dupes    <target>              # find duplicates
    neuros-db fix-text <target>              # repair "?" in titles
    neuros-db lyrics   <target> ~/Music      # lyrics only (bobris)
    neuros-db covers   <target> ~/Music      # album covers only (bobris)
    neuros-db songmap  <target> ~/Music      # song maps only (bobris)
    neuros-db backup   <target> [DIR]
    neuros-db disks                          # find a disk on a USB-IDE adapter

`<target>` is the mounted Neuros (e.g. `/run/media/you/NEUROS`) or a raw
disk (`/dev/sdX`). Run `neuros-db <command> --help` to see its options,
such as `--dry-run`, `--lrclib` and `--cover-lookup`.

## Build

With Rust 1.88 or newer:

    cargo build --release

## License

MIT. The database format work is based on
[positron](https://www.xiph.org/positron/) (BSD, Xiph.org Foundation); see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
