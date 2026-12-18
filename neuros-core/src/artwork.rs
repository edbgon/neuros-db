//! Album covers for the bobris firmware's Cover screen (Now Playing menu):
//! 112 x 112 pixels, black and white, as the player's LCD shows them.
//!
//! A cover comes from the PC side of a sync, in this order:
//!
//! 1. a picture in the song's tags (the front cover if there are several),
//! 2. an image file in the song's folder (`cover`, `folder`, `front`,
//!    `album`... `.jpg`/`.png`, else the biggest image there),
//! 3. optionally, the Cover Art Archive (<https://coverartarchive.org>),
//!    found through MusicBrainz (<https://musicbrainz.org>) by album
//!    artist and album.  Off unless asked for; answers (also "not found")
//!    are cached on this computer, so each album is asked once.
//!
//! The picture is cropped to a square, scaled, its levels stretched and
//! dithered (Atkinson) to one bit.  Covers are written to `artwork.dat` in
//! the root of the Neuros, found by the same file key as the song maps
//! (see [`crate::songmap::key`]); songs with the same picture share it.
//!
//! `artwork.dat` (all numbers big-endian):
//!
//! ```text
//! header, 32 bytes: "NART", u16 version (1), u16 log2(slots), u16 width,
//!                   u16 height (112 x 112), u32 offset of the path index
//!                   in 16-bit words (0 = none; the player doesn't read
//!                   it), zeros
//! slots:            12 bytes each: u32 key hash, u32 size (0 = empty
//!                   slot), u32 offset of the song's picture, in 16-bit
//!                   words from the start of the file
//! picture:          column by column, left to right; each column
//!                   (height + 15) / 16 words, the top row in the highest
//!                   bit; 1 = black (the LCD's own layout)
//! ```
//!
//! The path index is as in `lyrics.dat`: u32 count, then per song u32 key
//! hash, u32 size, u16 path bytes, the Neuros-relative path (UTF-8),
//! padded to a word.  Slots are probed as in `songmap.dat`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::songmap::Key;
use crate::vfs::{self, Vfs};
use crate::{Error, Result};

/// The file in the Neuros root.
pub const FILE_NAME: &str = "artwork.dat";
const MAGIC: &[u8; 4] = b"NART";
const VERSION: u16 = 1;
const HEADER: usize = 32;
const SLOT: usize = 12;
/// Picture size in pixels.
pub const SIDE: usize = 112;
const COL_WORDS: usize = SIDE.div_ceil(16);
/// Bytes of one packed picture.
pub const PICTURE_BYTES: usize = SIDE * COL_WORDS * 2;

/// A packed picture (`PICTURE_BYTES` long).
pub type Picture = Vec<u8>;

// ---------------------------------------------------------------------------
// Pictures

/// Turns an image file's bytes (JPEG, PNG, GIF, BMP, WebP) into a packed
/// 1-bit picture; None if it can't be read.
pub fn convert(data: &[u8]) -> Option<Picture> {
    let img = image::load_from_memory(data).ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    // centre square (covers are square; scans and screenshots nearly so)
    let s = w.min(h);
    let img = img.crop_imm((w - s) / 2, (h - s) / 2, s, s);
    let img = img.resize_exact(SIDE as u32, SIDE as u32, image::imageops::FilterType::Lanczos3).to_luma8();
    let mut v: Vec<f32> = img.pixels().map(|p| p.0[0] as f32 / 255.0).collect();
    stretch(&mut v);
    Some(pack(&dither(v)))
}

/// Stretches the levels so the darkest 2 % are black and the lightest 2 %
/// white (dark or washed-out covers keep their detail).
fn stretch(v: &mut [f32]) {
    let mut s: Vec<f32> = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let lo = s[s.len() / 50];
    let hi = s[s.len() - 1 - s.len() / 50];
    if hi - lo < 0.05 {
        return;
    }
    for x in v.iter_mut() {
        *x = ((*x - lo) / (hi - lo)).clamp(0.0, 1.0);
    }
}

/// Atkinson dithering of SIDE x SIDE grey levels (0 black .. 1 white),
/// row by row: true = black.
fn dither(mut v: Vec<f32>) -> Vec<bool> {
    let n = SIDE as isize;
    let mut out = vec![false; SIDE * SIDE];
    for y in 0..n {
        for x in 0..n {
            let i = (y * n + x) as usize;
            let old = v[i];
            let black = old < 0.5;
            out[i] = black;
            let err = (old - if black { 0.0 } else { 1.0 }) / 8.0;
            for (dx, dy) in [(1, 0), (2, 0), (-1, 1), (0, 1), (1, 1), (0, 2)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && nx < n && ny < n {
                    v[(ny * n + nx) as usize] += err;
                }
            }
        }
    }
    out
}

/// Row-major pixels (true = black) in the player's layout.
fn pack(px: &[bool]) -> Picture {
    let mut out = Vec::with_capacity(PICTURE_BYTES);
    for x in 0..SIDE {
        for w in 0..COL_WORDS {
            let mut word = 0u16;
            for b in 0..16 {
                let y = w * 16 + b;
                if y < SIDE && px[y * SIDE + x] {
                    word |= 0x8000 >> b;
                }
            }
            out.extend_from_slice(&word.to_be_bytes());
        }
    }
    out
}

/// A packed picture back as rows of pixels (true = black), for previews.
pub fn unpack(p: &[u8]) -> Vec<bool> {
    let mut px = vec![false; SIDE * SIDE];
    for x in 0..SIDE {
        for w in 0..COL_WORDS {
            let i = 2 * (x * COL_WORDS + w);
            let Some(b) = p.get(i..i + 2) else { return px };
            let word = u16::from_be_bytes([b[0], b[1]]);
            for b in 0..16 {
                let y = w * 16 + b;
                if y < SIDE && word & (0x8000 >> b) != 0 {
                    px[y * SIDE + x] = true;
                }
            }
        }
    }
    px
}

// ---------------------------------------------------------------------------
// artwork.dat

/// The bytes of `artwork.dat` for these songs, with the path index of the
/// songs in `paths` (Neuros-relative paths).
pub fn encode(songs: &HashMap<Key, Picture>, paths: &HashMap<Key, String>) -> Vec<u8> {
    let mut log2 = 4u16;
    while (1usize << log2) < songs.len() * 2 {
        log2 += 1;
    }
    let slots = 1usize << log2;
    let mut keys: Vec<&Key> = songs.keys().collect();
    keys.sort();
    let mut table = vec![[0u32; 3]; slots];
    let mut blocks: Vec<u8> = Vec::new();
    let mut placed: HashMap<&[u8], u32> = HashMap::new();
    let data_at = (HEADER + slots * SLOT) / 2;
    for k in keys {
        let pic = &songs[k][..];
        let at = *placed.entry(pic).or_insert_with(|| {
            let at = (data_at + blocks.len() / 2) as u32;
            blocks.extend_from_slice(pic);
            at
        });
        let mut s = k.0 as usize & (slots - 1);
        while table[s][1] != 0 {
            s = (s + 1) & (slots - 1);
        }
        table[s] = [k.0, k.1.max(1), at];
    }
    let mut out = Vec::with_capacity(HEADER + slots * SLOT + blocks.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(&log2.to_be_bytes());
    out.extend_from_slice(&(SIDE as u16).to_be_bytes());
    out.extend_from_slice(&(SIDE as u16).to_be_bytes());
    out.resize(HEADER, 0);
    for e in table {
        for v in e {
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    out.extend_from_slice(&blocks);
    let mut idx: Vec<(&Key, &String)> = paths.iter().filter(|(k, _)| songs.contains_key(k)).collect();
    if !idx.is_empty() {
        idx.sort();
        let at = (out.len() / 2) as u32;
        out[12..16].copy_from_slice(&at.to_be_bytes());
        out.extend_from_slice(&(idx.len() as u32).to_be_bytes());
        for (k, p) in idx {
            let b = p.as_bytes();
            let b = &b[..b.len().min(u16::MAX as usize)];
            out.extend_from_slice(&k.0.to_be_bytes());
            out.extend_from_slice(&k.1.to_be_bytes());
            out.extend_from_slice(&(b.len() as u16).to_be_bytes());
            out.extend_from_slice(b);
            if b.len() % 2 == 1 {
                out.push(0);
            }
        }
    }
    out
}

fn u32_at(d: &[u8], i: usize) -> Option<u32> {
    d.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// The songs' pictures and the path index of `artwork.dat` bytes (empty if
/// not one).
pub fn parse(d: &[u8]) -> (HashMap<Key, Picture>, HashMap<Key, String>) {
    let mut songs = HashMap::new();
    let mut paths = HashMap::new();
    if d.len() < HEADER || &d[..4] != MAGIC || u16::from_be_bytes([d[4], d[5]]) != VERSION {
        return (songs, paths);
    }
    let log2 = u16::from_be_bytes([d[6], d[7]]);
    let side = (u16::from_be_bytes([d[8], d[9]]), u16::from_be_bytes([d[10], d[11]]));
    if log2 > 24 || side != (SIDE as u16, SIDE as u16) {
        return (songs, paths);
    }
    for s in 0..(1usize << log2) {
        let at = HEADER + s * SLOT;
        let (Some(h), Some(size), Some(off)) = (u32_at(d, at), u32_at(d, at + 4), u32_at(d, at + 8)) else { break };
        if size == 0 {
            continue;
        }
        if let Some(p) = d.get(2 * off as usize..2 * off as usize + PICTURE_BYTES) {
            songs.insert((h, size), p.to_vec());
        }
    }
    if let Some(at) = u32_at(d, 12).map(|w| 2 * w as usize).filter(|&a| a > 0)
        && let Some(n) = u32_at(d, at)
    {
        let mut i = at + 4;
        for _ in 0..n {
            let (Some(h), Some(sz)) = (u32_at(d, i), u32_at(d, i + 4)) else { break };
            let Some(len) = d.get(i + 8..i + 10).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) else { break };
            let Some(p) = d.get(i + 10..i + 10 + len) else { break };
            paths.insert((h, sz), String::from_utf8_lossy(p).into_owned());
            i += 10 + len + len % 2;
        }
    }
    (songs, paths)
}

/// The pictures and path index of the Neuros's `artwork.dat` (empty if
/// there is none).
pub fn read_all(vfs: &dyn Vfs) -> Result<(HashMap<Key, Picture>, HashMap<Key, String>)> {
    let Some(rel) = vfs::find_file_ci(vfs, "", FILE_NAME) else { return Ok(Default::default()) };
    let d = vfs.read_file(&rel).map_err(|e| Error::Other(format!("reading {FILE_NAME}: {e}")))?;
    Ok(parse(&d))
}

fn write_all(vfs: &dyn Vfs, songs: &HashMap<Key, Picture>, paths: &HashMap<Key, String>) -> Result<()> {
    let rel = vfs::find_file_ci(vfs, "", FILE_NAME).unwrap_or_else(|| FILE_NAME.to_string());
    vfs.write_file(&rel, &encode(songs, paths)).map_err(|e| Error::Other(format!("writing {FILE_NAME}: {e}")))
}

/// Neuros-relative paths (lower case, without a drive) of the songs with a
/// cover in the Neuros's `artwork.dat`, with their pictures.
pub fn covers_by_path(vfs: &dyn Vfs) -> HashMap<String, Picture> {
    let Ok((songs, paths)) = read_all(vfs) else { return HashMap::new() };
    paths
        .into_iter()
        .filter_map(|(k, p)| songs.get(&k).map(|pic| (crate::lyrics::norm_path(&p), pic.clone())))
        .collect()
}

// ---------------------------------------------------------------------------
// Sources on the PC

/// Image file extensions looked at in a song's folder.
const IMAGE_EXT: [&str; 6] = ["jpg", "jpeg", "png", "webp", "bmp", "gif"];
/// Preferred names, best first.
const COVER_NAMES: [&str; 8] =
    ["cover", "folder", "front", "album", "albumart", "albumartlarge", "artwork", "albumartsmall"];

/// The cover image file in a song's folder: a known name, else the
/// biggest image file there.
pub fn folder_image(song: &Path) -> Option<PathBuf> {
    let dir = song.parent()?;
    let mut imgs: Vec<(PathBuf, String, u64)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_lowercase();
            if !IMAGE_EXT.contains(&ext.as_str()) || !p.is_file() {
                return None;
            }
            let stem = p.file_stem()?.to_str()?.to_lowercase();
            let size = e.metadata().ok()?.len();
            Some((p, stem, size))
        })
        .collect();
    imgs.sort_by(|a, b| a.0.cmp(&b.0));
    for name in COVER_NAMES {
        if let Some((p, _, _)) = imgs.iter().find(|(_, s, _)| s == name) {
            return Some(p.clone());
        }
    }
    imgs.into_iter().max_by_key(|(_, _, n)| *n).map(|(p, _, _)| p)
}

/// Album facts the online lookup matches on, and the tag's own picture.
#[derive(Debug, Clone, Default)]
pub struct AlbumInfo {
    /// Album artist, else artist.
    pub artist: String,
    pub album: String,
    /// The front cover in the tags (or the first picture).
    pub picture: Option<Vec<u8>>,
}

/// Album artist, album and tag picture of a PC file (lofty; nothing for
/// WMA).
pub fn album_info(p: &Path) -> Option<AlbumInfo> {
    use lofty::picture::PictureType;
    use lofty::prelude::*;
    let f = lofty::read_from_path(p).ok()?;
    let mut i = AlbumInfo::default();
    for tag in f.tags() {
        if i.picture.is_none() {
            let pics = tag.pictures();
            i.picture = pics
                .iter()
                .find(|p| p.pic_type() == PictureType::CoverFront)
                .or_else(|| pics.first())
                .map(|p| p.data().to_vec());
        }
    }
    if let Some(tag) = f.primary_tag().or_else(|| f.first_tag()) {
        let artist =
            tag.get_string(lofty::tag::ItemKey::AlbumArtist).or_else(|| tag.artist().map(|_| "")).unwrap_or("");
        i.artist = if artist.is_empty() {
            tag.artist().map(|s| s.to_string()).unwrap_or_default()
        } else {
            artist.to_string()
        };
        i.artist = i.artist.trim().to_string();
        i.album = tag.album().map(|s| s.trim().to_string()).unwrap_or_default();
    }
    Some(i)
}

// ---------------------------------------------------------------------------
// Cover Art Archive

/// MusicBrainz search + Cover Art Archive, paced to MusicBrainz's one
/// request a second.
pub struct CoverArt {
    agent: ureq::Agent,
    ua: String,
    next: Instant,
    gap: Duration,
    net_retry: Vec<Duration>,
}

impl Default for CoverArt {
    fn default() -> Self {
        Self::new()
    }
}

/// Score MusicBrainz must give an album to be taken.
const MIN_SCORE: i64 = 90;

impl CoverArt {
    pub fn new() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        CoverArt {
            agent,
            ua: format!("neuros-db/{} (https://github.com/edbgon/neuros-db)", env!("CARGO_PKG_VERSION")),
            next: Instant::now(),
            gap: Duration::from_millis(1100),
            net_retry: [2, 5, 15, 30].map(Duration::from_secs).to_vec(),
        }
    }

    fn wait(&mut self, cancel: &AtomicBool) -> Result<()> {
        while Instant::now() < self.next {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Other("cancelled".into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// One GET: the body, or Ok(None) on 404.  Retries dropped connections
    /// and "busy" answers.
    fn get(&mut self, url: &str, params: &[(&str, String)], cancel: &AtomicBool) -> Result<Option<Vec<u8>>> {
        let mut net_tries = 0;
        let mut busy_tries = 0;
        while busy_tries < 5 {
            self.wait(cancel)?;
            let mut req = self.agent.get(url).header("User-Agent", &self.ua);
            for (k, v) in params {
                req = req.query(k, v);
            }
            let r = req.call();
            self.next = Instant::now() + self.gap;
            let mut r = match r {
                Ok(r) => r,
                Err(e) => {
                    if net_tries >= self.net_retry.len() {
                        return Err(Error::Other(format!("cover lookup: {e}")));
                    }
                    self.next = Instant::now() + self.net_retry[net_tries];
                    net_tries += 1;
                    continue;
                }
            };
            match r.status().as_u16() {
                200 => {
                    let body = r
                        .body_mut()
                        .with_config()
                        .limit(20 << 20)
                        .read_to_vec()
                        .map_err(|e| Error::Other(format!("cover lookup: {e}")))?;
                    return Ok(Some(body));
                }
                // not there, or no answer for this query: not found
                c @ 400..=499 if c != 429 => return Ok(None),
                429 | 503 => {
                    let secs = r
                        .headers()
                        .get("Retry-After")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok())
                        .unwrap_or(5)
                        .clamp(1, 120);
                    self.next = Instant::now() + Duration::from_secs(secs);
                    busy_tries += 1;
                }
                s => return Err(Error::Other(format!("cover lookup: HTTP {s}"))),
            }
        }
        Err(Error::Other("cover lookup: the server stays busy".into()))
    }

    /// The front cover of this album (image bytes), Ok(None) if there is
    /// none.
    pub fn lookup(&mut self, artist: &str, album: &str, cancel: &AtomicBool) -> Result<Option<Vec<u8>>> {
        let q = format!("releasegroup:\"{}\" AND artist:\"{}\"", lucene(album), lucene(artist));
        let Some(body) = self.get(
            "https://musicbrainz.org/ws/2/release-group",
            &[("query", q), ("fmt", "json".into()), ("limit", "5".into())],
            cancel,
        )?
        else {
            return Ok(None);
        };
        let v: serde_json::Value =
            serde_json::from_slice(&body).map_err(|e| Error::Other(format!("cover lookup: {e}")))?;
        let groups = v.get("release-groups").and_then(|g| g.as_array()).cloned().unwrap_or_default();
        for g in groups.iter().take(3) {
            let score = g.get("score").and_then(|s| s.as_i64()).unwrap_or(0);
            let Some(id) = g.get("id").and_then(|s| s.as_str()) else { continue };
            if score < MIN_SCORE {
                break;
            }
            if let Some(img) =
                self.get(&format!("https://coverartarchive.org/release-group/{id}/front-250"), &[], cancel)?
            {
                return Ok(Some(img));
            }
        }
        Ok(None)
    }
}

/// Quotes and backslashes escaped for a quoted Lucene term.
fn lucene(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Cover Art Archive answers already had, one file per album:
/// `<hash>.img` (found) or `.none` (not found; asked again after
/// [`RETRY_DAYS`]).
pub fn cache_dir() -> PathBuf {
    crate::device::config_file("cover-cache")
}

/// Days before an album the archive didn't have is asked for again.
pub const RETRY_DAYS: u64 = 30;

/// Days before an album whose lookup failed (server error, timeout) is
/// asked again; a run that stops because the server or the network is
/// down doesn't count these.
pub const FAIL_RETRY_DAYS: u64 = 7;

/// Albums in a row that couldn't be looked up before a run gives up.
pub const MAX_FAILED_IN_ROW: usize = 5;

/// The cache name of an album: FNV-1a of "artist\0album", lower case.
fn album_hash(artist: &str, album: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{}\0{}", artist.to_lowercase(), album.to_lowercase()).bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn cache_name(h: u64, ext: &str) -> PathBuf {
    cache_dir().join(format!("{h:016x}.{ext}"))
}

/// Whether this cache file exists and is younger than `days`.
fn fresh(p: &Path, days: u64) -> bool {
    std::fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .is_some_and(|t| t.elapsed().unwrap_or_default() < Duration::from_secs(days * 86_400))
}

/// Some(Some(image)) found, Some(None) recently not found or failed, None
/// never asked (or long enough ago to ask again).
fn cache_get(h: u64) -> Option<Option<Vec<u8>>> {
    if let Ok(d) = std::fs::read(cache_name(h, "img")) {
        return Some(Some(d));
    }
    (fresh(&cache_name(h, "none"), RETRY_DAYS) || fresh(&cache_name(h, "fail"), FAIL_RETRY_DAYS)).then_some(None)
}

/// Marks an album whose lookup failed (or, `false`, takes the mark away).
fn cache_fail(h: u64, failed: bool) {
    if failed {
        let _ = std::fs::create_dir_all(cache_dir());
        let _ = std::fs::write(cache_name(h, "fail"), b"");
    } else {
        let _ = std::fs::remove_file(cache_name(h, "fail"));
    }
}

fn cache_put(h: u64, a: &Option<Vec<u8>>) {
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::remove_file(cache_name(h, "fail"));
    match a {
        Some(d) => {
            let _ = std::fs::write(cache_name(h, "img"), d);
            let _ = std::fs::remove_file(cache_name(h, "none"));
        }
        None => {
            let _ = std::fs::write(cache_name(h, "none"), b"");
        }
    }
}

// ---------------------------------------------------------------------------
// Update

#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Songs (of the pairs given) with a cover in `artwork.dat` now.
    pub with_cover: usize,
    pub from_tags: usize,
    pub from_folder: usize,
    /// From the Cover Art Archive, in this run or from the cache.
    pub from_online: usize,
    /// Albums looked up online in this run.
    pub asked: usize,
    /// Of the pairs, songs with no cover anywhere.
    pub missing: usize,
    /// Albums that couldn't be looked up (server errors or network
    /// trouble); asked again after [`FAIL_RETRY_DAYS`].
    pub failed: usize,
}

/// Finds covers for these (PC file, Neuros path) pairs and writes
/// `artwork.dat`, keeping songs already in it that the pairs don't cover.
/// `online`: also look up albums with no local cover.  `progress(done,
/// total)` over the pairs.  When cancelled while looking up, what was
/// found so far is still written.
pub fn update(
    vfs: &dyn Vfs,
    pairs: &[(PathBuf, String)],
    online: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Report> {
    let (mut table, mut paths) = read_all(vfs)?;
    let mut rep = Report::default();
    let mut caa = online.then(CoverArt::new);
    let mut stopped = None;
    // albums failed in a row (marked; unmarked again if the run stops
    // because the server or the network is down)
    let mut streak: Vec<u64> = Vec::new();
    // images already converted in this run (an album's songs share them)
    let mut converted: HashMap<u64, Option<Picture>> = HashMap::new();
    let mut convert_cached = |data: &[u8]| -> Option<Picture> {
        let h = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
            ^ data.len() as u64;
        converted.entry(h).or_insert_with(|| convert(data)).clone()
    };
    // albums looked up in this run that failed (not asked again now)
    let mut failed_albums: std::collections::HashSet<u64> = Default::default();
    for (i, (host, dev)) in pairs.iter().enumerate() {
        progress(i, pairs.len());
        if cancel.load(Ordering::Relaxed) {
            stopped = Some(Error::Other("cancelled".into()));
            break;
        }
        let Some(k) = std::fs::File::open(host)
            .ok()
            .and_then(|mut f| f.metadata().ok().map(|m| m.len()).and_then(|n| crate::songmap::key(&mut f, n).ok()))
        else {
            continue;
        };
        paths.insert(k, dev.clone());
        let info = album_info(host).unwrap_or_default();
        // 1: the tags
        if let Some(p) = info.picture.as_deref().and_then(&mut convert_cached) {
            table.insert(k, p);
            rep.from_tags += 1;
            rep.with_cover += 1;
            continue;
        }
        // 2: an image in the folder
        if let Some(p) = folder_image(host).and_then(|f| std::fs::read(f).ok()).and_then(|d| convert_cached(&d)) {
            table.insert(k, p);
            rep.from_folder += 1;
            rep.with_cover += 1;
            continue;
        }
        // 3: the Cover Art Archive (cached)
        let mut found = None;
        if !info.album.is_empty() && !info.artist.is_empty() {
            let h = album_hash(&info.artist, &info.album);
            match cache_get(h) {
                Some(Some(d)) => found = convert_cached(&d),
                Some(None) => {}
                None if failed_albums.contains(&h) => {}
                None => {
                    if let Some(caa) = caa.as_mut() {
                        rep.asked += 1;
                        match caa.lookup(&info.artist, &info.album, cancel) {
                            Ok(a) => {
                                streak.clear();
                                cache_put(h, &a);
                                found = a.as_deref().and_then(&mut convert_cached);
                            }
                            Err(e) => {
                                if cancel.load(Ordering::Relaxed) {
                                    stopped = Some(e);
                                    break;
                                }
                                streak.push(h);
                                cache_fail(h, true);
                                if streak.len() >= MAX_FAILED_IN_ROW {
                                    for &f in &streak {
                                        cache_fail(f, false);
                                    }
                                    rep.failed -= streak.len() - 1;
                                    stopped = Some(e);
                                    break;
                                }
                                failed_albums.insert(h);
                                rep.failed += 1;
                            }
                        }
                    }
                }
            }
        }
        match found {
            Some(p) => {
                table.insert(k, p);
                rep.from_online += 1;
                rep.with_cover += 1;
            }
            None => {
                table.remove(&k);
                rep.missing += 1;
            }
        }
    }
    progress(pairs.len(), pairs.len());
    write_all(vfs, &table, &paths)?;
    match stopped {
        Some(e) => Err(e),
        None => Ok(rep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        let img = image::GrayImage::from_fn(w, h, |x, y| image::Luma([f(x, y)]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn converts_and_packs() {
        // left half black, right half white, on a wide image (cropped)
        let d = png(300, 200, |x, _| if x < 150 { 0 } else { 255 });
        let p = convert(&d).unwrap();
        assert_eq!(p.len(), PICTURE_BYTES);
        let px = unpack(&p);
        assert!(px[10 * SIDE + 5]); // left: black
        assert!(!px[10 * SIDE + SIDE - 5]); // right: white
        // column 0 is all black: its 7 words are 0xFFFF
        assert!(p[..COL_WORDS * 2].iter().all(|&b| b == 0xFF));
        // a mid grey dithers to about half black
        let g = convert(&png(64, 64, |_, _| 128)).unwrap();
        let black = unpack(&g).iter().filter(|&&b| b).count();
        assert!(black > 0 && black < SIDE * SIDE, "{black}");
        assert!(convert(b"not an image").is_none());
    }

    #[test]
    fn table_round_trip_shares_pictures() {
        let a = convert(&png(50, 50, |x, y| ((x * y) % 256) as u8)).unwrap();
        let b = convert(&png(50, 50, |x, _| (x * 5) as u8)).unwrap();
        let mut songs = HashMap::new();
        let mut paths = HashMap::new();
        for i in 0..30u32 {
            songs.insert((i * 7919, 1000 + i), if i % 3 == 0 { b.clone() } else { a.clone() });
            paths.insert((i * 7919, 1000 + i), format!("C:/MUSIC/{i}.mp3"));
        }
        let d = encode(&songs, &paths);
        // two pictures stored, not thirty
        let slots = 64;
        assert_eq!(d.len() - (HEADER + slots * SLOT) - index_len(&paths), 2 * PICTURE_BYTES);
        let (s2, p2) = parse(&d);
        assert_eq!(s2, songs);
        assert_eq!(p2, paths);
    }

    fn index_len(paths: &HashMap<Key, String>) -> usize {
        4 + paths.values().map(|p| 10 + p.len() + p.len() % 2).sum::<usize>()
    }

    /// The player's lookup (MENU__cover.c _cvFind), on the words.
    fn player_find(d: &[u8], key: Key) -> Option<usize> {
        let w = |i: usize| u16::from_be_bytes([d[2 * i], d[2 * i + 1]]);
        let l = |i: usize| ((w(i) as u32) << 16) | w(i + 1) as u32;
        if (w(0), w(1), w(2), w(4), w(5)) != (0x4E41, 0x5254, 1, 112, 112) {
            return None;
        }
        let slots = 1u32 << w(3);
        let mut s = key.0 & (slots - 1);
        for _ in 0..64 {
            let at = 16 + s as usize * 6;
            if l(at + 2) == 0 {
                return None;
            }
            if l(at) == key.0 && l(at + 2) == key.1 {
                return Some(l(at + 4) as usize);
            }
            s = (s + 1) & (slots - 1);
        }
        None
    }

    #[test]
    fn player_finds_each_song() {
        let pics: Vec<Picture> =
            (0..5u32).map(|n| convert(&png(40, 40, move |x, y| ((x + y * n) * 9 % 256) as u8)).unwrap()).collect();
        let mut songs = HashMap::new();
        for i in 0..200u32 {
            // hash-like keys (some collide in the low bits: probing)
            songs.insert((i.wrapping_mul(2_654_435_761), 5000 + i), pics[(i % 5) as usize].clone());
        }
        let d = encode(&songs, &HashMap::new());
        for (k, p) in &songs {
            let at = player_find(&d, *k).unwrap();
            assert_eq!(&d[2 * at..2 * at + PICTURE_BYTES], &p[..]);
        }
        assert!(player_find(&d, (3, 1)).is_none());
    }

    #[test]
    fn update_from_folder_and_tags() {
        let pc = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        let a = pc.path().join("a").join("a.mp3");
        let b = pc.path().join("b").join("b.ogg");
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::write(&a, vec![1u8; 3000]).unwrap();
        std::fs::write(&b, vec![2u8; 4000]).unwrap();
        std::fs::write(pc.path().join("a").join("Folder.JPG"), png(80, 80, |x, _| (x * 3) as u8)).unwrap();
        // a bigger image that isn't the named one
        std::fs::write(pc.path().join("a").join("back.png"), png(300, 300, |_, _| 0)).unwrap();
        let vfs = crate::vfs::StdVfs::new(dev.path());
        let never = AtomicBool::new(false);
        let pairs = vec![(a.clone(), "C:/MUSIC/a.mp3".to_string()), (b.clone(), "C:/MUSIC/b.ogg".to_string())];
        let r = update(&vfs, &pairs, false, &never, |_, _| {}).unwrap();
        assert_eq!((r.with_cover, r.from_folder, r.missing, r.asked), (1, 1, 1, 0));
        let by_path = covers_by_path(&vfs);
        assert_eq!(by_path.len(), 1);
        assert!(by_path.contains_key("music/a.mp3"));
        // the named image was taken (a gradient, not the black back.png)
        let px = unpack(&by_path["music/a.mp3"]);
        assert!(px.iter().any(|&b| b) && px.iter().any(|&b| !b));
        // the images removed: the song's cover goes on the next run
        std::fs::remove_file(pc.path().join("a").join("Folder.JPG")).unwrap();
        std::fs::remove_file(pc.path().join("a").join("back.png")).unwrap();
        update(&vfs, &pairs, false, &never, |_, _| {}).unwrap();
        assert!(covers_by_path(&vfs).is_empty());
    }

    #[test]
    fn lucene_quoting() {
        assert_eq!(lucene(r#"Say "Hi" \o/"#), r#"Say \"Hi\" \\o/"#);
    }
}
