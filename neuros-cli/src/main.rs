use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use neuros_core::device::default_backup_dir;
use neuros_core::reader::load_database;
use neuros_core::vfs::{self, Vfs};
use neuros_core::{BuildOptions, DeviceInfo, Drive, ScanItem, ScanOptions, Source, SwapMode, WriteOptions};

#[derive(Parser)]
#[command(name = "neuros-db", version, about = "Build the database for a Neuros audio player")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Swap {
    /// Detect from the boot signature.
    Auto,
    /// Byte-swapped (Neuros hard disk on a USB-IDE adapter).
    On,
    /// Normal byte order.
    Off,
}

/// A setting with a suggestion from the device.
#[derive(Clone, Copy, ValueEnum)]
enum Toggle {
    /// As suggested for this device (see `info`).
    Auto,
    On,
    Off,
}

#[derive(Args, Clone)]
struct Target {
    /// Mounted device folder, or a raw disk / image (e.g. /dev/sdc) for a
    /// Neuros hard disk connected through a USB-IDE adapter.
    target: PathBuf,
    /// Byte order for raw disks.
    #[arg(long, value_enum, default_value_t = Swap::Auto)]
    swap: Swap,
    /// Accented letters (åäöæøé...) in titles and lyrics, for the bobris
    /// firmware's fonts: auto = on for bobris11 or later; off = ASCII.
    #[arg(long, value_enum, default_value_t = Toggle::Auto, value_name = "auto|on|off")]
    accents: Toggle,
}

impl Target {
    fn source(&self) -> Source {
        if self.target.is_dir() {
            Source::Mounted(self.target.clone())
        } else {
            let swap = match self.swap {
                Swap::Auto => SwapMode::Auto,
                Swap::On => SwapMode::Swapped,
                Swap::Off => SwapMode::Normal,
            };
            Source::Raw { path: self.target.clone(), swap }
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// List attached disks that could be a directly-connected Neuros drive.
    Disks,
    /// Show what is known about a device.
    Info(Target),
    /// Scan for MP3/Ogg/WMA/WAV/FLAC files and list what would go in the database.
    Scan(ScanArgs),
    /// Scan and write a new database to the device.
    Build {
        #[command(flatten)]
        scan: ScanArgs,
        /// Rename files with non-ASCII names instead of skipping them.
        #[arg(long)]
        rename: bool,
        /// Don't back up the current WOID_DB first.
        #[arg(long)]
        no_backup: bool,
        /// Backup directory.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// Sort "The Examples" under T instead of E.
        #[arg(long)]
        keep_the: bool,
        /// Write even if the target doesn't look like a Neuros.
        #[arg(long)]
        force: bool,
        /// Artist/Album menu (firmware >= 2.14): auto = on if the firmware
        /// supports it or the current database already has it.
        #[arg(long, value_enum, default_value_t = Toggle::Auto, value_name = "auto|on|off")]
        artist_albums: Toggle,
        /// Open read-only, build and verify the database in memory, write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Print the tracks in the device's audio database.
    Dump(Target),
    /// Check the device's audio database for consistency.
    Verify(Target),
    /// Copy MP3/Ogg/WMA/WAV/FLAC files (or folders) onto the device and update the database.
    Add {
        #[command(flatten)]
        target: Target,
        /// Files or folders on this computer.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Put everything in this device folder instead of MUSIC/Artist/Album.
        #[arg(long)]
        to: Option<String>,
        /// Keep the folder structure of the folders given (under --to, or
        /// MUSIC) instead of sorting by tags.
        #[arg(long)]
        keep_folders: bool,
        /// Artist/Album menu: auto|on|off.
        #[arg(long, value_enum, default_value_t = Toggle::Auto, value_name = "auto|on|off")]
        artist_albums: Toggle,
        /// Don't back up the current WOID_DB first.
        #[arg(long)]
        no_backup: bool,
    },
    /// Repair "?" that old taggers left for apostrophes and dashes
    /// ("Don?t" → "Don't", "1990?1999" → "1990-1999") in the device's database.
    FixText {
        #[command(flatten)]
        target: Target,
        /// Only show what would change.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        no_backup: bool,
    },
    /// Find duplicate songs on the device (and optionally delete the extra copies).
    Dupes {
        #[command(flatten)]
        target: Target,
        /// Also list the same song on other albums (best-ofs, compilations).
        #[arg(long)]
        other_albums: bool,
        /// Delete the extra copies (identical and same-album ones; with
        /// --other-albums also those). The suggested copy of each group is kept.
        #[arg(long)]
        delete: bool,
        /// With --delete: show what would be deleted, don't write.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        no_backup: bool,
    },
    /// Make a device folder match a music folder on this computer.
    Sync {
        #[command(flatten)]
        target: Target,
        /// Music folder on this computer.
        pc_folder: PathBuf,
        /// Device folder to sync into.
        #[arg(long, default_value = "MUSIC")]
        to: String,
        /// Also delete audio files in that device folder that aren't on the PC.
        #[arg(long)]
        delete: bool,
        /// Also copy PC files that are second copies of a song (same artist,
        /// title and album) already on the Neuros. By default they're skipped.
        #[arg(long)]
        keep_dupes: bool,
        /// Only show what would happen.
        #[arg(long)]
        dry_run: bool,
        /// Don't back up the current WOID_DB first.
        #[arg(long)]
        no_backup: bool,
        /// Don't make song maps (the bobris firmware's Song Map screen).
        #[arg(long)]
        no_songmap: bool,
        /// Don't gather synced lyrics (the bobris firmware's Lyrics screen).
        #[arg(long)]
        no_lyrics: bool,
        /// Also look up synced lyrics on LRCLIB (lrclib.net) for songs with no
        /// .lrc file or lyrics tag. Sends artist, title, album and length;
        /// about 85 songs a minute, each asked once.
        #[arg(long)]
        lrclib: bool,
        /// Don't make album covers (the bobris firmware's Cover screen).
        #[arg(long)]
        no_covers: bool,
        /// Also look up covers on the Cover Art Archive (via MusicBrainz)
        /// for albums with no picture in the tags or the folder. Sends album
        /// artist and album; one album a second, each asked once.
        #[arg(long)]
        cover_lookup: bool,
    },
    /// Gather synced lyrics (lyrics.dat) for a device already synced from
    /// PC_FOLDER: .lrc files next to the songs, lyrics tags, and with
    /// --lrclib, LRCLIB. Stop with Ctrl-C and run again to go on.
    Lyrics {
        #[command(flatten)]
        target: Target,
        /// Music folder on this computer.
        pc_folder: PathBuf,
        /// Device folder it was synced into.
        #[arg(long, default_value = "MUSIC")]
        to: String,
        /// Also look up songs on LRCLIB (lrclib.net). Sends artist, title,
        /// album and length; about 85 songs a minute, each asked once.
        #[arg(long)]
        lrclib: bool,
    },
    /// Make album covers (artwork.dat) for a device already synced from
    /// PC_FOLDER: pictures in the tags, image files in the song folders
    /// (cover.jpg, folder.jpg...), and with --cover-lookup, the Cover Art
    /// Archive. Stop with Ctrl-C and run again to go on.
    Covers {
        #[command(flatten)]
        target: Target,
        /// Music folder on this computer.
        pc_folder: PathBuf,
        /// Device folder it was synced into.
        #[arg(long, default_value = "MUSIC")]
        to: String,
        /// Also look up albums on the Cover Art Archive (via MusicBrainz).
        /// Sends album artist and album; one album a second, each asked once.
        #[arg(long)]
        cover_lookup: bool,
    },
    /// Make song maps (songmap.dat) for a device already synced from PC_FOLDER.
    Songmap {
        #[command(flatten)]
        target: Target,
        /// Music folder on this computer.
        pc_folder: PathBuf,
        /// Device folder it was synced into.
        #[arg(long, default_value = "MUSIC")]
        to: String,
    },
    /// Edit database fields of tracks whose title/artist/album/path contains MATCH.
    /// Edits are stored on the device and survive rescans.
    Edit {
        #[command(flatten)]
        target: Target,
        /// Case-insensitive text to find tracks by.
        #[arg(long = "match")]
        pattern: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        artist: Option<String>,
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        genre: Option<String>,
        /// Remove stored edits of the matched tracks instead.
        #[arg(long)]
        forget: bool,
        /// Only list the matched tracks.
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete tracks whose title/artist/album/path contains MATCH from the
    /// device (files and database records). Lists them unless --yes is given.
    Delete {
        #[command(flatten)]
        target: Target,
        /// Case-insensitive text to find tracks by.
        #[arg(long = "match")]
        pattern: String,
        /// Really delete the listed tracks.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        no_backup: bool,
    },
    /// Copy the device's WOID_DB to a folder on this computer.
    Backup {
        #[command(flatten)]
        target: Target,
        /// Destination (default: the standard backup folder).
        dest: Option<PathBuf>,
    },
}

#[derive(Args)]
struct ScanArgs {
    #[command(flatten)]
    target: Target,
    /// Folder to scan, relative to the device root (default: whole device).
    #[arg(long)]
    music: Option<String>,
    /// Force drive letter C (hard disk) or D (flash).
    #[arg(long, value_parser = ["C", "D", "c", "d"])]
    drive: Option<String>,
    /// Leave out the device's own recordings (WOID_RECORD).
    #[arg(long)]
    no_recordings: bool,
    /// Leave artist/album/genre empty instead of "Unknown ...".
    #[arg(long)]
    no_placeholders: bool,
}

/// Accept the music folder as a host path under a mounted device, too.
fn music_rel(src: &Source, music: &Option<String>) -> String {
    let Some(m) = music else { return String::new() };
    if let Source::Mounted(root) = src
        && let Ok(rel) = Path::new(m).strip_prefix(root)
    {
        return neuros_core::scan::normalize_rel(&rel.to_string_lossy());
    }
    neuros_core::scan::normalize_rel(m)
}

fn audio_dir(vfs: &dyn Vfs) -> Result<String> {
    let db = vfs::find_dir_ci(vfs, "", "WOID_DB").context("no WOID_DB on the device")?;
    vfs::find_dir_ci(vfs, &db, "audio").context("no WOID_DB/audio database found")
}

fn do_scan(vfs: &dyn Vfs, info: &mut DeviceInfo, a: &ScanArgs, src: &Source) -> Result<Vec<ScanItem>> {
    if let Some(d) = &a.drive {
        info.drive = if d.eq_ignore_ascii_case("d") { Drive::D } else { Drive::C };
        info.drive_reason = "set on command line".into();
    }
    let opts = ScanOptions {
        music_dir: music_rel(src, &a.music),
        include_recordings: !a.no_recordings,
        placeholders: !a.no_placeholders,
    };
    let cancel = AtomicBool::new(false);
    let items = neuros_core::scan(vfs, info.drive, &opts, &info.existing_recordings(), &cancel, |d, t| {
        if d % 50 == 0 || d == t {
            eprint!("\rreading tags {d}/{t}");
        }
    })?;
    eprintln!();
    Ok(items)
}

fn lyrics(vfs: &dyn Vfs, pairs: &[(PathBuf, String)], online: bool, accents: bool, cancel: &AtomicBool) -> Result<()> {
    let start = std::time::Instant::now();
    let r = neuros_core::lyrics::update(vfs, pairs, online, accents, cancel, |d, t| {
        if d % 25 == 0 || d == t {
            let left = if online && d > 0 && d < t {
                let s = start.elapsed().as_secs_f64() / d as f64 * (t - d) as f64;
                format!(", at most ~{} min left", (s / 60.0).ceil() as u64)
            } else {
                String::new()
            };
            eprint!("\rlyrics: {d}/{t}{left}      ");
        }
    });
    eprintln!();
    let r = r?;
    println!(
        "lyrics: {} songs have synced lyrics ({} from .lrc files, {} from tags, {} from LRCLIB; asked LRCLIB {} times now), {} without",
        r.with_lyrics, r.from_files, r.from_tags, r.from_lrclib, r.asked, r.missing
    );
    if r.failed > 0 {
        println!(
            "lyrics: {} songs couldn't be looked up (server or network trouble); they are asked again in a week",
            r.failed
        );
    }
    Ok(())
}

fn covers(vfs: &dyn Vfs, pairs: &[(PathBuf, String)], online: bool, cancel: &AtomicBool) -> Result<()> {
    let r = neuros_core::artwork::update(vfs, pairs, online, cancel, |d, t| {
        if d % 25 == 0 || d == t {
            eprint!("\rcovers: {d}/{t}      ");
        }
    });
    eprintln!();
    let r = r?;
    println!(
        "covers: {} songs have a cover ({} from tags, {} from image files, {} from the Cover Art Archive; looked up {} albums now), {} without",
        r.with_cover, r.from_tags, r.from_folder, r.from_online, r.asked, r.missing
    );
    if r.failed > 0 {
        println!(
            "covers: {} albums couldn't be looked up (server or network trouble); they are asked again in a week",
            r.failed
        );
    }
    Ok(())
}

fn songmaps(vfs: &dyn Vfs, pairs: &[(PathBuf, String)], cancel: &AtomicBool) -> Result<()> {
    let mut phase = 0;
    let r = neuros_core::songmap::update(vfs, pairs, cancel, |d, t| {
        if d == t && phase == 0 {
            phase = 1;
            eprintln!("\rsong maps: checked {t} songs");
        } else if phase == 0 && d % 50 == 0 {
            eprint!("\rsong maps: checking {d}/{t}");
        } else if phase == 1 {
            eprint!("\rsong maps: decoding {d}/{t}   ");
        }
    })?;
    eprintln!();
    println!(
        "song maps: {} songs mapped ({} decoded now), {} not decodable (WMA or damaged)",
        r.mapped, r.decoded, r.failed
    );
    Ok(())
}

fn print_info(info: &DeviceInfo) {
    println!("device:    {}", info.location);
    println!("serial:    {}", info.serial.as_deref().unwrap_or("-"));
    println!("firmware:  {}", info.firmware.as_deref().unwrap_or("-"));
    if let Some(b) = info.total_bytes {
        println!("size:      {} MB", b >> 20);
    }
    println!("drive:     {} ({})", info.drive.prefix(), info.drive_reason);
    println!("art/alb:   {} ({})", if info.artist_albums { "on" } else { "off" }, info.artist_albums_reason);
    println!("accents:   {} ({})", if info.accents { "on" } else { "off" }, info.accents_reason);
    match (&info.existing, &info.existing_error) {
        (Some(db), _) => println!("database:  {} tracks", db.tracks().len()),
        (None, Some(e)) => println!("database:  unreadable: {e}"),
        _ => println!("database:  none"),
    }
}

fn fmt_time(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

fn open(t: &Target, writable: bool) -> Result<(Source, Box<dyn Vfs>, DeviceInfo)> {
    let src = t.source();
    let (vfs, probe) = src.open(writable)?;
    let mut info = neuros_core::inspect(vfs.as_ref(), probe);
    match t.accents {
        Toggle::Auto => {}
        Toggle::On => (info.accents, info.accents_reason) = (true, "--accents on".into()),
        Toggle::Off => (info.accents, info.accents_reason) = (false, "--accents off".into()),
    }
    Ok((src, vfs, info))
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Disks => {
            let disks = neuros_core::rawdisk::list_disks();
            if disks.is_empty() {
                println!("no unmounted disks found (you may need root or the 'disk' group)");
            }
            for d in disks {
                match (&d.probe, &d.error) {
                    (Some(p), _) => println!("{}  {}\n    {}", d.path.display(), d.description, p.summary()),
                    (None, Some(e)) => println!("{}  {}\n    {e}", d.path.display(), d.description),
                    _ => {}
                }
            }
        }
        Cmd::Info(t) => print_info(&open(&t, false)?.2),
        Cmd::Scan(a) => {
            let (src, vfs, mut info) = open(&a.target, false)?;
            let items = do_scan(vfs.as_ref(), &mut info, &a, &src)?;
            print_info(&info);
            for it in &items {
                let t = &it.track;
                println!(
                    "{:<40} | {:<24} | {:<24} | {:>6} | {}",
                    t.title,
                    t.artist.as_deref().unwrap_or(""),
                    t.album.as_deref().unwrap_or(""),
                    fmt_time(t.duration_secs),
                    t.device_path
                );
                for w in &it.warnings {
                    println!("    ! {w}");
                }
            }
            println!("{} files", items.len());
        }
        Cmd::Build { scan, rename, no_backup, backup_dir, keep_the, force, artist_albums, dry_run } => {
            let (src, vfs, mut info) = open(&scan.target, !dry_run)?;
            let items = do_scan(vfs.as_ref(), &mut info, &scan, &src)?;
            print_info(&info);
            if !info.looks_like_neuros() && !force {
                bail!("{} has no sn.txt or WOID_DB; pass --force to write anyway", info.location);
            }
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: !keep_the,
                    artist_albums: match artist_albums {
                        Toggle::Auto => info.artist_albums,
                        Toggle::On => true,
                        Toggle::Off => false,
                    },
                    accents: info.accents,
                },
                rename_files: rename,
                backup_dir: (!no_backup).then(|| backup_dir.unwrap_or_else(default_backup_dir)),
                drive: None,
                dry_run,
            };
            let r = neuros_core::write_database(vfs.as_ref(), &info, &items, &opts)?;
            vfs.finish().context("flushing to disk")?;
            if let Some(n) = r.artist_album_entries {
                println!("art/alb:   {n} artist entries");
            }
            if dry_run {
                for (from, to) in &r.renamed {
                    println!("would rename: {from} -> {to}");
                }
                println!("dry run: built and verified {} tracks in memory; nothing was written", r.tracks_written);
                return Ok(());
            }
            if let Some(b) = &r.backup {
                println!("backup:    {}", b.display());
            }
            for (from, to) in &r.renamed {
                println!("renamed:   {from} -> {to}");
            }
            for (p, why) in &r.skipped {
                println!("skipped:   {p} ({why}; use --rename)");
            }
            for d in &r.created_dbs {
                println!("created:   empty {d} database");
            }
            println!("wrote {} tracks", r.tracks_written);
        }
        Cmd::Dump(t) => {
            let (_, vfs, _) = open(&t, false)?;
            let db = load_database(vfs.as_ref(), &audio_dir(vfs.as_ref())?, "audio")?;
            for t in db.tracks() {
                println!(
                    "{} | artist={:?} album={:?} genre={:?} rec={:?} | {} | {} KB | {}",
                    t.title,
                    t.keys[1],
                    t.keys[2],
                    t.keys[3],
                    t.keys[4],
                    fmt_time(t.time),
                    t.size_kb,
                    t.path
                );
            }
        }
        Cmd::Add { target, files, to, keep_folders, artist_albums, no_backup } => {
            let (_, vfs, info) = open(&target, true)?;
            print_info(&info);
            let root = vfs::find_dir_ci(vfs.as_ref(), "", "MUSIC").unwrap_or_else(|| "MUSIC".into());
            let layout = match (to, keep_folders) {
                (to, true) => neuros_core::AddLayout::KeepFolders(to.unwrap_or_else(|| root.clone())),
                (Some(f), false) => neuros_core::AddLayout::Folder(f),
                (None, false) => neuros_core::AddLayout::ByTags,
            };
            let plan = neuros_core::plan_add(&files, &layout, &root, true);
            if plan.is_empty() {
                bail!("no MP3 or Ogg files given");
            }
            for p in &plan {
                println!("  {} -> {}", p.host.display(), p.dest);
            }
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: true,
                    artist_albums: match artist_albums {
                        Toggle::Auto => info.artist_albums,
                        Toggle::On => true,
                        Toggle::Off => false,
                    },
                    accents: info.accents,
                },
                rename_files: true,
                backup_dir: (!no_backup).then(default_backup_dir),
                drive: None,
                dry_run: false,
            };
            let fallback = ScanOptions { music_dir: String::new(), include_recordings: true, placeholders: true };
            let mut rate = neuros_core::Rate::new();
            let r = neuros_core::add_files(vfs.as_ref(), &info, &plan, &opts, &fallback, |d, t| {
                let r = rate.update(d, t).map(|r| format!(", {r}")).unwrap_or_default();
                eprint!("\rcopying {:.1}/{:.1} MB{r}   ", d as f64 / 1e6, t as f64 / 1e6);
            })?;
            eprintln!();
            vfs.finish().context("flushing to disk")?;
            if let Some(b) = &r.backup {
                println!("backup:    {}", b.display());
            }
            for f in &r.already_present {
                println!("already there: {f}");
            }
            println!("added {} file(s); database has {} tracks", r.added.len(), r.tracks_written);
        }
        Cmd::Sync {
            target,
            pc_folder,
            to,
            delete,
            keep_dupes,
            dry_run,
            no_backup,
            no_songmap,
            no_lyrics,
            lrclib,
            no_covers,
            cover_lookup,
        } => {
            let (_, vfs, info) = open(&target, !dry_run)?;
            print_info(&info);
            let cancel = AtomicBool::new(false);
            let known = info
                .existing
                .as_ref()
                .map(|db| db.tracks().iter().map(|t| t.to_track()).collect::<Vec<_>>())
                .unwrap_or_default();
            let plan = neuros_core::sync::plan_sync(
                vfs.as_ref(),
                &known,
                &pc_folder,
                &to,
                true,
                !keep_dupes,
                &cancel,
                |d, t| {
                    if d % 50 == 0 || d == t {
                        eprint!("\rcomparing {d}/{t}");
                    }
                },
            )?;
            eprintln!();
            use neuros_core::sync::{Match, SyncAction};
            for e in plan.entries.iter().filter(|e| e.action != SyncAction::Unchanged || e.matched != Match::Path) {
                if e.action == SyncAction::Skip {
                    println!(
                        "  {:9} {} = {}",
                        "duplicate",
                        e.host.strip_prefix(&plan.pc_root).unwrap_or(&e.host).display(),
                        e.dup_of.as_deref().unwrap_or("")
                    );
                    continue;
                }
                let a = match (e.action, e.matched) {
                    (SyncAction::Copy, _) => "new",
                    (_, Match::Tags) => "re-tagged",
                    (SyncAction::Update, _) => "changed",
                    _ => "same",
                };
                if e.matched == Match::Path || e.matched == Match::None {
                    println!("  {a:9} {}", e.dest);
                } else {
                    let rel = e.host.strip_prefix(&plan.pc_root).unwrap_or(&e.host);
                    println!("  {a:9} {} = {}", e.dest, rel.display());
                }
            }
            for (p, _) in &plan.extra {
                println!("  {:9} {p}", if delete { "remove" } else { "extra" });
            }
            let (n, c, u) =
                (plan.count(SyncAction::Copy).0, plan.count(SyncAction::Update).0, plan.count(SyncAction::Unchanged).0);
            println!(
                "{n} new, {c} changed, {u} unchanged ({} under another name, {} matched by tags), {} skipped as duplicates, {} only on the Neuros",
                plan.matched(Match::Content),
                plan.matched(Match::Tags),
                plan.count(SyncAction::Skip).0,
                plan.extra.len()
            );
            if dry_run {
                println!("dry run: nothing written");
                return Ok(());
            }
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: true,
                    artist_albums: info.artist_albums,
                    accents: info.accents,
                },
                rename_files: true,
                backup_dir: (!no_backup).then(default_backup_dir),
                drive: None,
                dry_run: false,
            };
            let fallback = ScanOptions { music_dir: String::new(), include_recordings: true, placeholders: true };
            let mut rate = neuros_core::Rate::new();
            let r = neuros_core::sync::apply_sync(vfs.as_ref(), &info, &plan, delete, &opts, &fallback, |d, t| {
                let r = rate.update(d, t).map(|r| format!(", {r}")).unwrap_or_default();
                eprint!("\rcopying {:.1}/{:.1} MB{r}   ", d as f64 / 1e6, t as f64 / 1e6);
            })?;
            eprintln!();
            let pairs = neuros_core::songmap::sync_pairs(&plan, &r);
            if !no_songmap {
                songmaps(vfs.as_ref(), &pairs, &cancel)?;
            }
            if !no_lyrics {
                lyrics(vfs.as_ref(), &pairs, lrclib, info.accents, &cancel)?;
            }
            if !no_covers {
                covers(vfs.as_ref(), &pairs, cover_lookup, &cancel)?;
            }
            vfs.finish().context("flushing to disk")?;
            println!("copied {}, removed {}; database has {} tracks", r.added.len(), r.deleted.len(), r.tracks_written);
        }
        Cmd::Songmap { target, pc_folder, to } => {
            let (_, vfs, info) = open(&target, true)?;
            print_info(&info);
            let cancel = AtomicBool::new(false);
            let known = info
                .existing
                .as_ref()
                .map(|db| db.tracks().iter().map(|t| t.to_track()).collect::<Vec<_>>())
                .unwrap_or_default();
            let plan =
                neuros_core::sync::plan_sync(vfs.as_ref(), &known, &pc_folder, &to, true, true, &cancel, |d, t| {
                    if d % 50 == 0 || d == t {
                        eprint!("\rcomparing {d}/{t}");
                    }
                })?;
            eprintln!();
            let pairs: Vec<_> = plan
                .entries
                .iter()
                .filter(|e| e.action == neuros_core::sync::SyncAction::Unchanged)
                .map(|e| (e.host.clone(), e.dest.clone()))
                .collect();
            songmaps(vfs.as_ref(), &pairs, &cancel)?;
            vfs.finish().context("flushing to disk")?;
        }
        Cmd::Lyrics { target, pc_folder, to, lrclib } => {
            let (_, vfs, info) = open(&target, true)?;
            print_info(&info);
            let cancel = AtomicBool::new(false);
            let known = info
                .existing
                .as_ref()
                .map(|db| db.tracks().iter().map(|t| t.to_track()).collect::<Vec<_>>())
                .unwrap_or_default();
            let plan =
                neuros_core::sync::plan_sync(vfs.as_ref(), &known, &pc_folder, &to, true, true, &cancel, |d, t| {
                    if d % 50 == 0 || d == t {
                        eprint!("\rcomparing {d}/{t}");
                    }
                })?;
            eprintln!();
            let pairs: Vec<_> = plan
                .entries
                .iter()
                .filter(|e| e.action == neuros_core::sync::SyncAction::Unchanged)
                .map(|e| (e.host.clone(), e.dest.clone()))
                .collect();
            lyrics(vfs.as_ref(), &pairs, lrclib, info.accents, &cancel)?;
            vfs.finish().context("flushing to disk")?;
        }
        Cmd::Covers { target, pc_folder, to, cover_lookup } => {
            let (_, vfs, info) = open(&target, true)?;
            print_info(&info);
            let cancel = AtomicBool::new(false);
            let known = info
                .existing
                .as_ref()
                .map(|db| db.tracks().iter().map(|t| t.to_track()).collect::<Vec<_>>())
                .unwrap_or_default();
            let plan =
                neuros_core::sync::plan_sync(vfs.as_ref(), &known, &pc_folder, &to, true, true, &cancel, |d, t| {
                    if d % 50 == 0 || d == t {
                        eprint!("\rcomparing {d}/{t}");
                    }
                })?;
            eprintln!();
            let pairs: Vec<_> = plan
                .entries
                .iter()
                .filter(|e| e.action == neuros_core::sync::SyncAction::Unchanged)
                .map(|e| (e.host.clone(), e.dest.clone()))
                .collect();
            covers(vfs.as_ref(), &pairs, cover_lookup, &cancel)?;
            vfs.finish().context("flushing to disk")?;
        }
        Cmd::FixText { target, dry_run, no_backup } => {
            let (_, vfs, info) = open(&target, !dry_run)?;
            print_info(&info);
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: true,
                    artist_albums: info.artist_albums,
                    accents: info.accents,
                },
                rename_files: true,
                backup_dir: (!no_backup).then(default_backup_dir),
                drive: None,
                dry_run,
            };
            let (changes, r) = neuros_core::textfix::fix_database(vfs.as_ref(), &info, &opts)?;
            for c in &changes {
                println!("  {:6} {:>4}x  {}  ->  {}", c.field.name(), c.tracks, c.old, c.new);
            }
            let tracks: usize = changes.iter().map(|c| c.tracks).sum();
            println!("{} values fixed ({tracks} track fields)", changes.len());
            if changes.is_empty() || dry_run {
                if dry_run {
                    println!("dry run: nothing written");
                }
                return Ok(());
            }
            vfs.finish().context("flushing to disk")?;
            if let Some(b) = &r.backup {
                println!("backup:    {}", b.display());
            }
            println!("database rewritten with {} tracks", r.tracks_written);
        }
        Cmd::Dupes { target, other_albums, delete, dry_run, no_backup } => {
            use neuros_core::dedupe::Relation;
            let writing = delete && !dry_run;
            let (_, vfs, info) = open(&target, writing)?;
            print_info(&info);
            let groups = neuros_core::dedupe::find_duplicates(
                vfs.as_ref(),
                &info,
                other_albums,
                &AtomicBool::new(false),
                |d, t| {
                    eprint!("\rreading {d}/{t}");
                },
            )?;
            eprintln!();
            let mut doomed = Vec::new();
            let mut bytes = 0u64;
            for g in &groups {
                println!("{}", g.name);
                for f in &g.files {
                    let del = delete && f.relation != Relation::Keeper && (f.relation.suggest_delete() || other_albums);
                    let mark = if del { "DEL" } else { "" };
                    let t = f.track.duration_secs;
                    println!(
                        "  {mark:3} {:11} {:>3}:{:02} {:>4} kbps {:>5.1} MB  {}",
                        f.relation.label(),
                        t / 60,
                        t % 60,
                        f.kbps,
                        f.size as f64 / 1e6,
                        f.path
                    );
                    if del {
                        doomed.push(f.path.clone());
                        bytes += f.size;
                    }
                }
            }
            let count = |r: Relation| groups.iter().flat_map(|g| &g.files).filter(|f| f.relation == r).count();
            println!(
                "{} songs with copies: {} identical, {} same album, {} other album",
                groups.len(),
                count(Relation::Identical),
                count(Relation::SameAlbum),
                count(Relation::OtherAlbum)
            );
            if doomed.is_empty() {
                return Ok(());
            }
            println!(
                "{} {} files ({:.1} MB)",
                if dry_run { "dry run: would delete" } else { "deleting" },
                doomed.len(),
                bytes as f64 / 1e6
            );
            if dry_run {
                return Ok(());
            }
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: true,
                    artist_albums: info.artist_albums,
                    accents: info.accents,
                },
                rename_files: true,
                backup_dir: (!no_backup).then(default_backup_dir),
                drive: None,
                dry_run: false,
            };
            let r = neuros_core::dedupe::delete_tracks(vfs.as_ref(), &info, &doomed, &opts)?;
            vfs.finish().context("flushing to disk")?;
            if let Some(b) = &r.backup {
                println!("backup:    {}", b.display());
            }
            println!("deleted {} files; database has {} tracks", r.deleted.len(), r.tracks_written);
        }
        Cmd::Delete { target, pattern, yes, no_backup } => {
            let (_, vfs, info) = open(&target, yes)?;
            let db = info.existing.as_ref().context("no database on the device")?;
            let pat = pattern.to_lowercase();
            let tracks: Vec<_> = db
                .tracks()
                .iter()
                .map(|t| t.to_track())
                .filter(|t| {
                    [Some(&t.title), t.artist.as_ref(), t.album.as_ref(), Some(&t.device_path)]
                        .into_iter()
                        .flatten()
                        .any(|s| s.to_lowercase().contains(&pat))
                })
                .collect();
            for t in &tracks {
                println!("  {} | {} | {}", t.title, t.artist.as_deref().unwrap_or(""), t.device_path);
            }
            let mb: f64 = tracks.iter().map(|t| t.size_kb as f64 / 1024.0).sum();
            println!("{} tracks match ({mb:.1} MB)", tracks.len());
            if tracks.is_empty() {
                return Ok(());
            }
            if !yes {
                println!("nothing deleted; add --yes to delete these files from the device");
                return Ok(());
            }
            let paths: Vec<String> =
                tracks.iter().map(|t| t.device_path.get(3..).unwrap_or(&t.device_path).to_string()).collect();
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: true,
                    artist_albums: info.artist_albums,
                    accents: info.accents,
                },
                rename_files: true,
                backup_dir: (!no_backup).then(default_backup_dir),
                drive: None,
                dry_run: false,
            };
            let r = neuros_core::dedupe::delete_tracks(vfs.as_ref(), &info, &paths, &opts)?;
            vfs.finish().context("flushing to disk")?;
            if let Some(b) = &r.backup {
                println!("backup:    {}", b.display());
            }
            for (f, why) in &r.skipped {
                println!("  {f}: {why}");
            }
            println!("deleted {} files; database has {} tracks", r.deleted.len(), r.tracks_written);
        }
        Cmd::Edit { target, pattern, title, artist, album, genre, forget, dry_run } => {
            use neuros_core::overrides::Field;
            let (_, vfs, info) = open(&target, !dry_run)?;
            let db = info.existing.as_ref().context("no database on the device")?;
            let pat = pattern.to_lowercase();
            let tracks: Vec<_> = db
                .tracks()
                .iter()
                .map(|t| t.to_track())
                .filter(|t| {
                    [Some(&t.title), t.artist.as_ref(), t.album.as_ref(), Some(&t.device_path)]
                        .into_iter()
                        .flatten()
                        .any(|s| s.to_lowercase().contains(&pat))
                })
                .collect();
            for t in &tracks {
                println!(
                    "  {} | {} | {} | {}",
                    t.title,
                    t.artist.as_deref().unwrap_or(""),
                    t.album.as_deref().unwrap_or(""),
                    t.device_path
                );
            }
            println!("{} tracks match", tracks.len());
            let sets: Vec<(Field, String)> =
                [(Field::Title, title), (Field::Artist, artist), (Field::Album, album), (Field::Genre, genre)]
                    .into_iter()
                    .filter_map(|(f, v)| v.map(|v| (f, v)))
                    .collect();
            if dry_run || tracks.is_empty() || (sets.is_empty() && !forget) {
                return Ok(());
            }
            if tracks.len() > 1 && sets.iter().any(|(f, _)| *f == Field::Title) {
                bail!("--title would rename {} tracks; narrow --match to one track", tracks.len());
            }
            let mut ed = info.overrides.clone();
            for t in &tracks {
                if forget {
                    ed.clear(&t.device_path);
                }
                for (f, v) in &sets {
                    ed.set(&t.device_path, *f, v);
                }
            }
            let opts = WriteOptions {
                build: BuildOptions {
                    ignore_leading_the: true,
                    artist_albums: info.artist_albums,
                    accents: info.accents,
                },
                rename_files: true,
                backup_dir: Some(default_backup_dir()),
                drive: None,
                dry_run: false,
            };
            let r = neuros_core::device::save_edits(vfs.as_ref(), &info, &ed, &opts)?;
            vfs.finish().context("flushing to disk")?;
            println!("saved; {} tracks have stored edits", r.edited_tracks);
        }
        Cmd::Backup { target, dest } => {
            let (_, vfs, info) = open(&target, false)?;
            let db = info.db_dir.as_deref().context("no WOID_DB on the device")?;
            let dest = dest.unwrap_or_else(|| {
                default_backup_dir().join(format!(
                    "{}-{}",
                    info.serial.as_deref().unwrap_or("neuros"),
                    neuros_core::device::timestamp()
                ))
            });
            vfs::copy_to_host(vfs.as_ref(), db, &dest)?;
            println!("copied {db} to {}", dest.display());
        }
        Cmd::Verify(t) => {
            let (_, vfs, _) = open(&t, false)?;
            let db = load_database(vfs.as_ref(), &audio_dir(vfs.as_ref())?, "audio")?;
            let all = neuros_core::verify::verify(&db);
            for p in &all {
                println!("{p}");
            }
            let errors = all.iter().filter(|p| !neuros_core::verify::is_note(p)).count();
            if errors > 0 {
                bail!("{errors} problems");
            }
            println!("OK: {} tracks, no problems ({} notes)", db.tracks().len(), all.len());
        }
    }
    Ok(())
}
